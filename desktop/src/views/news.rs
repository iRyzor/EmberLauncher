//! News feed, reader sheet and their polling. Images arrive as local files.

use super::{on, widgets::*};
use crate::{
    app::{Ember, Overlay},
    assets::Source,
    engine::{Priority, Reply},
    links::{self, Article},
    model::{ImageStatus, ImagesResponse, NewsItem, NewsResponse, catalog},
};
use gpui_kit::component::text::TextView;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Default)]
struct Slot {
    response: NewsResponse,
    next: Option<Instant>,
    inflight: bool,
    refresh: bool,
}

impl Slot {
    fn due(&self) -> bool {
        !self.inflight && self.next.is_none_or(|t| t <= Instant::now())
    }

    fn settle(&mut self, response: Option<NewsResponse>) {
        self.inflight = false;
        let wait = match &response {
            None => 30,
            Some(r) if r.loading => 1,
            Some(r) if r.error.is_some() || r.news.as_ref().is_some_and(|n| n.partial) => 60,
            Some(_) => 15 * 60,
        };
        // A refresh pressed meanwhile is sent at once.
        self.next = (!self.refresh).then(|| Instant::now() + Duration::from_secs(wait));
        if let Some(mut response) = response {
            // A reply without content keeps what is already on screen.
            if response.news.is_none() {
                response.news = self.response.news.take();
            }
            self.response = response;
        }
    }
}

struct Open {
    game: String,
    id: u64,
    slot: Slot,
    clean: Option<Article>,
}

struct Image {
    status: ImageStatus,
    at: Instant,
}

#[derive(Default)]
pub struct NewsStore {
    feeds: HashMap<String, Slot>,
    article: Option<Open>,
    images: HashMap<String, Image>,
    images_inflight: bool,
}

/// The featured item and the columns of rows beside it.
#[derive(Debug, PartialEq)]
struct Grid {
    columns: usize,
    rows: usize,
    side: f32,
    feature: f32,
    height: f32,
}

impl Grid {
    const GAP: f32 = 16.;
    const ROW: f32 = 82.;
    const ROW_GAP: f32 = 9.;

    fn new(inner: f32, viewport: f32, items: usize) -> Self {
        let rows = match () {
            _ if inner < 1200. || viewport < 950. => 3,
            _ if inner < 1400. || viewport < 1040. => 4,
            _ => 5,
        };
        let room = match inner {
            w if w >= 1960. => 3,
            w if w >= 1400. => 2,
            _ => 1,
        };
        let columns = items.saturating_sub(1).div_ceil(rows).min(room);
        let side = if room == 1 {
            (inner * 0.45).min(400.)
        } else {
            (inner * 0.25).min(400.)
        };
        let gaps = Self::GAP * columns as f32;
        // With few items the rows take the space the banner would stretch into.
        let feature = (inner - side * columns as f32 - gaps).min(1200.);
        let side = ((inner - feature - gaps) / columns.max(1) as f32).max(side);
        Self {
            columns,
            rows,
            side,
            feature,
            height: rows as f32 * (Self::ROW + Self::ROW_GAP) - Self::ROW_GAP,
        }
    }

    fn top(&self) -> usize {
        1 + self.columns * self.rows
    }
}

fn parse<T: serde::de::DeserializeOwned>(reply: Reply) -> Option<T> {
    reply.ok().and_then(|v| serde_json::from_value(v).ok())
}

impl Ember {
    fn background<T: serde::de::DeserializeOwned + 'static>(
        &mut self,
        action: &'static str,
        payload: Value,
        window: &mut Window,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, Option<T>, &mut Window, &mut Context<Self>) + 'static,
    ) -> bool {
        let Some(reply) = self.request(Priority::Background, action, payload) else {
            return false;
        };
        cx.spawn_in(window, async move |this, cx| {
            let value = reply.await.ok().and_then(parse::<T>);
            let _ = this.update_in(cx, |this, window, cx| {
                done(this, value, window, cx);
                cx.notify();
            });
        })
        .detach();
        true
    }

    /// Runs every second and after opening an article.
    pub fn fetch_news(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for game in catalog::games().iter().filter(|g| g.news_page.is_some()) {
            let slot = self.news.feeds.entry(game.id.clone()).or_default();
            if !slot.due() {
                continue;
            }
            let payload = json!({"game_id": game.id, "refresh": slot.refresh});
            slot.refresh = false;
            slot.inflight = true;
            let id = game.id.clone();
            self.background::<NewsResponse>("news", payload, window, cx, move |this, r, w, cx| {
                if let Some(slot) = this.news.feeds.get_mut(&id) {
                    slot.settle(r);
                }
                this.fetch_images(w, cx);
            });
        }
        let reading = matches!(self.overlay, Some(Overlay::Reader(..)));
        if let Some(open) = self.news.article.as_mut().filter(|_| reading)
            && open.slot.due()
        {
            open.slot.inflight = true;
            let id = open.id;
            let payload = json!({"game_id": open.game, "article_id": id});
            self.background::<NewsResponse>("news", payload, window, cx, move |this, r, w, cx| {
                let games = catalog::games();
                if let Some(open) = this.news.article.as_mut().filter(|a| a.id == id) {
                    open.slot.settle(r);
                    open.clean = open
                        .slot
                        .response
                        .news
                        .as_ref()
                        .and_then(|n| n.article.as_ref())
                        .and_then(|a| a.content.as_deref())
                        .map(|c| links::sanitize(c, games));
                }
                this.fetch_images(w, cx);
            });
        }
        self.fetch_images(window, cx);
    }

    /// Asks for the images of what is on screen, 20 at a time.
    fn fetch_images(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.news.images_inflight {
            return;
        }
        let (game, urls) = match (&self.overlay, &self.page) {
            (Some(Overlay::Reader(game, id)), _) => {
                let mut urls: Vec<String> = self
                    .feed_item(game, *id)
                    .and_then(|i| i.image.clone())
                    .into_iter()
                    .collect();
                if let Some(clean) = self.news.article.as_ref().and_then(|a| a.clean.as_ref()) {
                    urls.extend(clean.images.iter().cloned());
                }
                (game.clone(), urls)
            }
            (_, crate::app::Page::Game(game)) => (
                game.clone(),
                self.items(game)
                    .iter()
                    .filter_map(|i| i.image.clone())
                    .collect(),
            ),
            _ => return,
        };
        let wanted: Vec<String> = urls
            .into_iter()
            .filter(|url| links::image_url(url).is_some())
            .filter(|url| match self.news.images.get(url) {
                None => true,
                Some(i) if i.status.loading => i.at.elapsed() >= Duration::from_millis(900),
                Some(i) => i.status.path.is_none() && i.at.elapsed() >= Duration::from_secs(60),
            })
            .take(20)
            .collect();
        if wanted.is_empty() {
            return;
        }
        let payload = json!({"game_id": game, "urls": wanted});
        self.news.images_inflight = self.background::<ImagesResponse>(
            "news_images",
            payload,
            window,
            cx,
            move |this, r, _, _| {
                this.news.images_inflight = false;
                let images = r.map(|r| r.images).unwrap_or_default();
                for url in wanted {
                    let status = images.get(&url).cloned().unwrap_or_default();
                    this.news.images.insert(
                        url,
                        Image {
                            status,
                            at: Instant::now(),
                        },
                    );
                }
            },
        );
    }

    fn image_path(&self, url: &str) -> Option<PathBuf> {
        self.news
            .images
            .get(url)
            .and_then(|i| i.status.path.as_deref())
            .map(PathBuf::from)
    }

    pub fn items(&self, game: &str) -> &[NewsItem] {
        self.news
            .feeds
            .get(game)
            .and_then(|s| s.response.news.as_ref())
            .map_or(&[], |n| n.items.as_slice())
    }

    fn feed_item(&self, game: &str, id: u64) -> Option<&NewsItem> {
        self.items(game).iter().find(|i| i.id == id)
    }

    pub fn unread(&self, game: &str) -> usize {
        self.items(game).iter().filter(|i| i.unread()).count()
    }

    fn mark_read(
        &mut self,
        game: &str,
        id: Option<u64>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(news) = self
            .news
            .feeds
            .get_mut(game)
            .and_then(|s| s.response.news.as_mut())
        else {
            return;
        };
        let mut changed = false;
        for item in &mut news.items {
            if id.is_none_or(|id| id == item.id) && item.unread() {
                item.read = Some(true);
                changed = true;
            }
        }
        if changed {
            let payload = match id {
                Some(id) => json!({"game_id": game, "ids": [id]}),
                None => json!({"game_id": game, "all": true}),
            };
            self.background::<Value>("news_read", payload, window, cx, |_, _, _, _| {});
            cx.notify();
        }
    }

    /// Lets go of what only the open reader needed.
    pub fn close_article(&mut self) {
        self.news.article = None;
        self.bitmaps.release_pictures();
    }

    pub fn open_article(
        &mut self,
        game: &str,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.bitmaps.release_pictures();
        self.news.article = Some(Open {
            game: game.into(),
            id,
            slot: Slot::default(),
            clean: None,
        });
        self.mark_read(game, Some(id), window, cx);
        // The overlay is not set yet; the next tick fetches the content.
        cx.defer_in(window, |this, window, cx| this.fetch_news(window, cx));
    }

    fn thumbnail(
        &mut self,
        url: Option<&str>,
        size: (f32, f32),
        radius: f32,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        match url.and_then(|u| self.image_path(u)) {
            Some(path) => self.bitmap(Source::File(path), size, 30, radius, cx),
            None => gradient(radius)
                .flex()
                .items_center()
                .justify_center()
                .child(ic("newspaper", 24., DIM))
                .into_any_element(),
        }
    }

    /// The featured image sits on top of its caption, so only its top corners are round.
    fn banner(
        &mut self,
        url: Option<&str>,
        size: (f32, f32),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let image = url.and_then(|u| self.image_path(u)).and_then(|path| {
            self.bitmaps
                .get(Source::File(path), size, 30, cx, |this| &mut this.bitmaps)
        });
        match image {
            Some(image) => {
                fill_box(image, |i| i.rounded_tl(px(13.)).rounded_tr(px(13.))).into_any_element()
            }
            None => self.thumbnail(None, size, 13., cx),
        }
    }

    fn meta(&self, item: &NewsItem) -> String {
        format!(
            "{} · {}",
            self.lang.label("news.category", &item.category),
            self.lang.date(item.published_at, false)
        )
    }

    fn news_row(&mut self, game: &str, item: &NewsItem, cx: &mut Context<Self>) -> Stateful<Div> {
        let thumb = self.thumbnail(item.image.as_deref(), (96., 64.), 7., cx);
        let (game, id) = (game.to_string(), item.id);
        press(("news", id as usize), item.title.clone())
            .h(px(82.))
            .flex_none()
            .p(px(9.))
            .rounded(px(12.))
            .bg(rgb(CARD))
            .border_1()
            .border_color(rgb(LINE))
            .hover(|s| s.border_color(rgb(0x4b5136)))
            .flex()
            .items_center()
            .gap(px(13.))
            .child(div().w(px(96.)).h_full().flex_none().child(thumb))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(txt(self.meta(item), 12., DIM))
                    .child(
                        div()
                            .text_size(px(13.))
                            .line_height(px(18.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(if item.unread() { TXT } else { 0xb4b6bd }))
                            .line_clamp(2)
                            .child(item.title.clone()),
                    ),
            )
            .when(item.unread(), |s| {
                s.child(div().size(px(8.)).flex_none().rounded_full().bg(rgb(LIME)))
            })
            .on_click(on(cx, move |this, window, cx| {
                this.open(Overlay::Reader(game.clone(), id), window, cx)
            }))
    }

    pub fn news_section(
        &mut self,
        game: &str,
        (width, height): (f32, f32),
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lang = self.lang;
        let Some(info) = catalog::get(game).filter(|g| g.news_page.is_some()) else {
            return div().into_any_element();
        };
        let slot = self.news.feeds.get(game);
        let response = slot.map(|s| s.response.clone()).unwrap_or_default();
        let loading = response.loading || slot.is_none_or(|s| s.next.is_none());
        let all: Vec<NewsItem> = self.items(game).to_vec();
        let list: Vec<NewsItem> = all
            .iter()
            .filter(|i| self.category == "all" || i.category == self.category)
            .cloned()
            .collect();
        let tabs = std::iter::once("all".to_string())
            .chain(info.categories.iter().cloned())
            .enumerate()
            .map(|(index, category)| {
                let selected = self.category == category;
                let label = lang.label("news.category", &category);
                press(("tab", index), label.clone())
                    .px(px(12.))
                    .py(px(6.))
                    .rounded(px(8.))
                    .when(selected, |d| d.bg(rgb(OLIVE)))
                    .when(!selected, |d| d.hover(|d| d.bg(rgb(0x1d1e22))))
                    .child(
                        txt(label, 13., if selected { LIME } else { SUB })
                            .font_weight(FontWeight::MEDIUM),
                    )
                    .on_click(on(cx, move |this, _, cx| {
                        this.category = category.clone();
                        this.shown = 4;
                        cx.notify();
                    }))
            })
            .collect::<Vec<_>>();
        let (mark, refresh) = (game.to_string(), game.to_string());
        let header = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(10.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(disp(lang.t("news.heading"), 20., FontWeight::BOLD))
                    .child(
                        icon_button("news-refresh", "refresh-cw", lang.t("news.refresh"), 32.)
                            .on_click(on(cx, move |this, window, cx| {
                                if let Some(slot) = this.news.feeds.get_mut(&refresh) {
                                    slot.refresh = true;
                                    slot.next = None;
                                }
                                this.fetch_news(window, cx);
                            })),
                    )
                    .when(self.unread(game) > 0, |s| {
                        s.child(
                            link("mark-read", lang.t("news.markAllRead"))
                                .on_click(on(cx, move |this, window, cx| {
                                    this.mark_read(&mark, None, window, cx)
                                })),
                        )
                    }),
            )
            .child(div().flex().flex_wrap().gap(px(2.)).children(tabs));

        let mut notes = Vec::new();
        if let Some(error) = &response.error {
            let mut text = lang.msg(error);
            if !all.is_empty() {
                text = format!("{text} {}", lang.t("news.cachedCopySuffix").trim());
            }
            notes.push(text);
        }
        if response.news.as_ref().is_some_and(|n| n.partial) {
            notes.push(lang.t("news.partialFailure"));
        }
        if response.cached && !all.is_empty() {
            notes.push(lang.t("news.refreshingCached"));
        }
        if list.is_empty() && response.error.is_none() {
            notes.push(lang.t(if loading && all.is_empty() {
                "news.loading"
            } else {
                "news.emptyCategory"
            }));
        }
        if let Some(at) = response.news.as_ref().map(|n| n.fetched_at as i64)
            && at > 0
        {
            notes.push(format!(
                "{} {}",
                lang.t("news.lastChecked"),
                lang.date(at, true)
            ));
        }

        let inner = width - 48.;
        let grid = Grid::new(inner, height, list.len());
        let (side, feature_width, image_height) = (grid.side, grid.feature, grid.height - 96.);
        let top = list.first().cloned().map(|first| {
            let image = self.banner(
                first.image.as_deref(),
                (feature_width - 2., image_height),
                cx,
            );
            let mut rows = list.iter().skip(1);
            let columns: Vec<_> = (0..grid.columns)
                .map(|_| {
                    let rows: Vec<_> = rows
                        .by_ref()
                        .take(grid.rows)
                        .map(|item| self.news_row(game, item, cx))
                        .collect();
                    div()
                        .w(px(side))
                        .flex_none()
                        .h_full()
                        .flex()
                        .flex_col()
                        .gap(px(Grid::ROW_GAP))
                        .children(rows)
                })
                .collect();
            let (id, game) = (first.id, game.to_string());
            div()
                .h(px(grid.height))
                .flex()
                .gap(px(16.))
                .child(
                    press("feature", first.title.clone())
                        .w(px(feature_width))
                        .flex_none()
                        .h_full()
                        .rounded(px(14.))
                        .overflow_hidden()
                        .border_1()
                        .border_color(rgb(LINE))
                        .hover(|s| s.border_color(rgb(0x7f9150)))
                        .bg(rgb(CARD))
                        .flex()
                        .flex_col()
                        .child(div().h(px(image_height)).w_full().flex_none().child(image))
                        .child(
                            div()
                                .flex_1()
                                .px(px(18.))
                                .flex()
                                .flex_col()
                                .justify_center()
                                .gap(px(4.))
                                .child(txt(self.meta(&first), 12., LEAF))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(9.))
                                        .when(first.unread(), |s| {
                                            s.child(
                                                div()
                                                    .size(px(8.))
                                                    .flex_none()
                                                    .rounded_full()
                                                    .bg(rgb(LIME)),
                                            )
                                        })
                                        .child(
                                            strong(first.title.clone(), 16., TXT)
                                                .min_w_0()
                                                .line_clamp(2),
                                        ),
                                ),
                        )
                        .on_click(on(cx, move |this, window, cx| {
                            this.open(Overlay::Reader(game.clone(), id), window, cx)
                        })),
                )
                .children(columns)
        });
        // `shown` counts from the four items of the smallest layout.
        let extra = self.shown.saturating_sub(4);
        let across = if inner >= 1400. { 3. } else { 2. };
        let more_width = ((inner - 12. * (across - 1.)) / across).floor();
        let more: Vec<_> = list
            .iter()
            .skip(grid.top())
            .take(extra)
            .map(|item| self.news_row(game, item, cx).w(px(more_width)))
            .collect();
        div()
            .mt(px(6.))
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(header)
            .children(top)
            .when(!more.is_empty(), |s| {
                s.child(div().flex().flex_wrap().gap(px(12.)).children(more))
            })
            .when(list.len() > grid.top() + extra, |s| {
                s.child(
                    div().flex().justify_center().child(
                        button(
                            "news-more",
                            "chevron-down",
                            lang.t("news.showMore"),
                            Kind::Plain,
                            36.,
                        )
                        .on_click(on(cx, |this, _, cx| {
                            this.shown = this.shown.max(4) + 6;
                            cx.notify();
                        })),
                    ),
                )
            })
            .children(notes.into_iter().map(|n| txt(n, 12., DIM)))
            .into_any_element()
    }

    pub fn reader(
        &mut self,
        game: &str,
        id: u64,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let lang = self.lang;
        let viewport = f32::from(window.viewport_size().width);
        let width = (viewport * 0.4).clamp(680., 960.).min(viewport - 100.);
        let banner_height = (width * 0.32).max(200.);
        let ids: Vec<u64> = self
            .items(game)
            .iter()
            .filter(|i| self.category == "all" || i.category == self.category)
            .map(|i| i.id)
            .collect();
        let at = ids.iter().position(|i| *i == id);
        let item = self.feed_item(game, id).cloned().unwrap_or_default();
        let open = self.news.article.as_ref().filter(|a| a.id == id);
        let html = open.and_then(|a| a.clean.as_ref()).map(|c| c.html.clone());
        let failure = open.and_then(|a| a.slot.response.error.clone());
        let files: Vec<(String, PathBuf)> = open
            .and_then(|a| a.clean.as_ref())
            .into_iter()
            .flat_map(|c| &c.images)
            .filter_map(|u| Some((u.clone(), self.image_path(u)?)))
            .collect();
        let images: Arc<HashMap<String, Arc<RenderImage>>> = Arc::new(
            files
                .into_iter()
                .filter_map(|(url, path)| {
                    let picture = self.bitmaps.picture(&path, cx, |this| &mut this.bitmaps)?;
                    Some((url, picture))
                })
                .collect(),
        );
        let banner = item
            .image
            .clone()
            .map(|url| self.thumbnail(Some(&url), (width, banner_height), 0., cx));
        let step = |name: &'static str,
                    icon: &str,
                    label: String,
                    to: Option<u64>,
                    cx: &mut Context<Self>| {
            let game = game.to_string();
            icon_button(name, icon, label, 36.)
                .when(to.is_none(), |s| s.opacity(0.35))
                .on_click(on(cx, move |this, window, cx| {
                    if let Some(to) = to {
                        this.open(Overlay::Reader(game.clone(), to), window, cx);
                    }
                }))
        };
        let previous = step(
            "previous",
            "arrow-left",
            lang.t("news.previous"),
            at.and_then(|k| k.checked_sub(1)).map(|k| ids[k]),
            cx,
        );
        let next = step(
            "next",
            "arrow-right",
            lang.t("news.next"),
            at.and_then(|k| ids.get(k + 1).copied()),
            cx,
        );
        let position = at.map_or_else(String::new, |k| {
            lang.tf(
                "news.position",
                &[
                    ("index", &(k + 1).to_string()),
                    ("count", &ids.len().to_string()),
                ],
            )
        });
        let url = item.url.clone();
        let title = catalog::get(game)
            .map(|g| g.title.clone())
            .unwrap_or_default();
        let content = match html {
            Some(html) => TextView::html(("article", id as usize), html)
                .image_source(move |uri| match images.get(uri.as_ref()) {
                    Some(picture) => ImageSource::Render(picture.clone()),
                    // Not ready yet; never fetched from the document URL.
                    None => ImageSource::Custom(Arc::new(|_, _| None)),
                })
                .on_link_click(|url, _, _, _| {
                    if links::news_link_allowed(url, catalog::games()) {
                        let _ = links::open_external(url);
                    }
                })
                .selectable(true)
                .text_size(px(15.))
                .into_any_element(),
            None => txt(
                match failure {
                    Some(error) => lang.msg(&error),
                    None => lang.t("news.loadingArticle"),
                },
                15.,
                SUB,
            )
            .into_any_element(),
        };
        let body = div()
            .size_full()
            .flex()
            .flex_col()
            .child(
                div()
                    .h(px(60.))
                    .px(px(16.))
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(px(4.))
                    .border_b_1()
                    .border_color(rgb(LINE))
                    .child(previous)
                    .child(next)
                    .child(txt(position, 13., DIM).ml(px(8.)).flex_1())
                    .child(
                        button(
                            "original",
                            "external-link",
                            lang.t("news.viewOriginal"),
                            Kind::Plain,
                            36.,
                        )
                        .on_click(on(cx, move |this, _, cx| {
                            let allowed = links::news_link_allowed(&url, catalog::games());
                            this.open_link(
                                allowed.then_some(url.as_str()),
                                "errors.news.linkNotAllowed",
                                cx,
                            );
                        })),
                    )
                    .child(self.close_button(36., cx)),
            )
            .child(
                div()
                    .id(("reader-body", id as usize))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(banner.map(|b| div().h(px(banner_height)).w_full().child(b)))
                    .child(
                        page(824.)
                            .px(px(32.))
                            .py(px(24.))
                            .gap(px(6.))
                            .child(txt(self.meta(&item), 13., LEAF))
                            .child(disp(item.title.clone(), 25., FontWeight::BOLD))
                            .child(
                                txt(lang.tf("news.teamOf", &[("game", &title)]), 13., DIM)
                                    .mb(px(14.)),
                            )
                            .child(content)
                            .child(txt(lang.t("news.originalContentNotice"), 12., DIM).mt(px(20.))),
                    ),
            );
        self.sheet(width, body, cx)
    }
}

#[cfg(test)]
mod tests {
    use super::Grid;

    #[test]
    fn news_grid_fits_every_window_size() {
        for width in (708..3000).step_by(13) {
            for viewport in [680., 820., 1000., 1080., 1440., 2160.] {
                for items in 1..40 {
                    let inner = width as f32;
                    let grid = Grid::new(inner, viewport, items);
                    let used = grid.feature + (grid.side + Grid::GAP) * grid.columns as f32;
                    let full = (used - inner).abs() < 0.01;
                    assert!(full || grid.columns == 0, "{inner} {items} {grid:?}");
                    assert!(grid.feature <= inner);
                    assert!(grid.feature >= 370., "{inner} {items} {grid:?}");
                    assert!(grid.columns == 0 || items > 1 + (grid.columns - 1) * grid.rows);
                }
            }
        }
        // The default window keeps its layout.
        let grid = Grid::new(988., 820., 20);
        assert_eq!((grid.columns, grid.rows, grid.height), (1, 3, 264.));
        assert_eq!(grid.top(), 4);
    }
}
