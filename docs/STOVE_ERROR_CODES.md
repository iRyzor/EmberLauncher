# STOVE result codes

STOVE APIs answer with an envelope `{"code": <int>, "message": ..., "value": ...}`, where `code` 0 means success. Ember maps every non-zero code to a catalog key (`errors.stove.*`) in `CODE_MESSAGES` in `engine/rust/src/auth.rs`. The server's `message` field is a developer string and is never shown to the user.

Codes not listed here are shown as `errors.stove.rejected` with the numeric code, so users can report them.

## Session

| Code | Ember behaviour |
|---|---|
| 40100–40104, 515, 516, 557, 558, 401000, 9001, 44010 | Session expired. Ember refreshes the session once, then asks for a new QR sign-in. |

## Maintenance and availability

| Code | Key | Notes |
|---|---|---|
| 503100 | `maintenance` / `maintenanceUntil` | Game maintenance. The end time is read from `endDt` or `end_dt` (epoch ms) and shown in UTC. |
| 40302 | `platformMaintenance` | STOVE platform maintenance. |
| 406101 | `preDownload` | Pre-download period; the game is not open yet. |
| 406102, 404000, 8000, 8001 | `tryLater` | Temporary failure; retry later. |

## Account restrictions

| Code | Key | Notes |
|---|---|---|
| 403101, 403201, 403202 | `sanctioned` / `sanctionedUntil` | Account sanction. Only `end_dt` is read from the payload. |
| 403102 | `accountProtected` | Account protection enabled by security policy. |
| 403103 | `policyRestricted` | Restricted for operation policy violation. |
| 403500 | `refundRestricted` | Restricted after a mobile-store refund. |
| 49500 | `unusualActivity` | Unusual activity; temporary block. Ember does not retry automatically. |
| 43100 | `loginProtected` | Login restricted for account protection. |
| 43106 | `tooManyAttempts` | Too many failed sign-in attempts. |
| 44002 | `accountDeletionPending` | Account deletion requested. |
| 44004 | `overseasLoginBlocked` | Blocked by the account's own overseas-login setting. |

## Requirements the user must complete on STOVE

| Code | Key |
|---|---|
| 44000, 406302 | `identityVerification` |
| 44011, 406304 | `emailVerification` |
| 406303 | `guardianConsent` |
| 406301 | `ageRequirement` |
| 900, 406400, 406401 | `termsRequired` |
| 404200 | `termsUnavailable` |
| 701 | `passwordUpdate` |
| 920 | `membershipExpired` |
| 932, 46501 | `designatedPc` |
| 44023 | `officialSiteLogin` |
| 49700–49703 | `captchaRequired` (Ember has no captcha UI) |

## Game access

| Code | Key |
|---|---|
| 401401, 403401 | `noGamePermission` |
| 406201–406203 | `regionBlocked` |
| 406701 | `gameUseCancelled` |

## Transport errors

| Condition | Key |
|---|---|
| Non-2xx HTTP status | `http` (`{status}`) |
| Connection failure | `network` |
| Sign-in response without tokens | `tokens` |
| Malformed or disallowed response | `unexpected` (`{kind}`) |

## Unconfirmed

- Which endpoint returns each code is inferred, not documented by STOVE.
- 70713 was seen once from `dpms/game/v3.1/live_version`; its meaning is unknown, so it falls back to `rejected`.
