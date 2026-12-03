# Photos (Live PhotoKit)

Photos is an optional, **on-demand** source powered directly by Apple's public PhotoKit framework. Apple Bridge never copies or mirrors your Photos library into its database — photos are queried and streamed only when requested.

- `bridge permissions guide` includes an optional Photos step; declining it leaves every other source working.
- Status checks and gateway startup never trigger a Photos prompt. Missing permission fails closed with a clear `forbidden` error.
- Because Photos is live, your Mac must be awake and connected. Photos does not appear in `bridge stats` or full-text `bridge search`.

---

## How Agents Use Photos over MCP

- **`photos_find`** searches by date range, type (`image`, `video`, `live_photo`, `screenshot`, `panorama`, `hdr`, etc.), album, favorite, or coordinates (`near: {lat, lon}`, `radius_m`). It returns up to **8** individual full-frame JPEG previews by default (max 20) that can be shown directly.
- **`photos_find(places: true)`** lists places where photos were taken — including `city`, `state`, `country`, `photo_count`, date range, representative `asset_id`, and **`lat`/`lon` coordinates** so agents can follow up with `photos_find(near: {lat, lon}, radius_m: ...)` without geocoding.
- **`photos_show`** fetches a single photo at full display resolution (edits included, orientation applied, no metadata, up to 3.75 MB). With `save: true`, it also saves the verified original file under `blobs/photo-files/` (`0700`/`0600`, auto-cleaned after 24 hours) for desktop apps to open or attach.
- **`messages_send(photos: [...])`** attaches up to 10 Photos asset IDs directly to an iMessage/SMS send.

---

## Operations Reference

All Photos operations share the same live query path across MCP, REST (`/v1/op/photos.*`), and `bridge call`.

| Catalog Operation | MCP Name | What It Does |
| --- | --- | --- |
| `photos.search` | `photos.search` | Cursor-paged live search (`start`/`end`, `type`, `album_id`, `favorite`, `near`/`radius_m`, `include_hidden`, `limit` 1–200) |
| `photos.places` | `photos.list_places` | Group photos by place with counts, dates, representative `asset_id`, and `lat`/`lon` |
| `photos.get` | `photos.get` | Full metadata, dimensions, coordinates, and resource inventory (original, edited, RAW, Live Photo video) |
| `photos.albums` | `photos.list_albums` | List user or smart albums with edit capabilities |
| `photos.preview` | `photos.preview` | Render a single JPEG preview (`max_px` 64–1536, default 512; `network_access` defaults to `true`) |
| `photos.contact_sheet` | `photos.preview_grid` | Render a numbered JPEG contact sheet (1–30 assets) for fast agent scanning |
| `photos.fetch` | `photos.download` | Start/read a chunked transfer (original resource or `rendition: "display"`), iCloud-enabled by default (`network_access: true`), up to **512 KiB per chunk** with SHA-256 verification |
| `photos.release` | `photos.release_download` | Cancel and delete a temporary transfer |
| `photos.favorite` | `photos.favorite` | Set or clear the favorite flag |
| `photos.album_create` / `rename` / `add` / `remove` / `delete` | `photos.create_album` / `rename_album` / `add_to_album` / `remove_from_album` / `delete_album` | Manage editable regular albums (never deletes assets) |

---

## Transfers, iCloud & Safety

- **iCloud by default:** Both previews and downloads set `network_access: true` so PhotoKit can fetch iCloud-only originals when your Mac optimizes storage. Pass `network_access: false` for local-only reads.
- **512 KiB chunked streaming:** Transfers stream in up to 512 KiB chunks with SHA-256 verification and are exempt from per-agent query rate limits. Up to 16 transfers can run concurrently; failed transfers free their slot immediately.
- **Zero lingering copies:** Temporary transfer files are created `0600` and unlinked immediately so only open descriptors hold the data — release, expiry, or crash removes them automatically.
- **Scopes & approvals:** Reads require `photos:read`; album/favorite writes require `photos:write` and a caller-supplied `request_id`. Photos writes never store private photo metadata or image bytes in the durable command ledger.
- **Public PhotoKit only:** Apple Bridge uses only Apple's public Photos framework — no private database reads, no asset deletion, and no original-photo editing.
