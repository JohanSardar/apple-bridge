# Voicemail Transcripts & Audio

Apple Bridge reads carrier voicemail metadata, transcripts, and local audio recordings without making any calls, mutations, or on-demand iCloud downloads.

## Reading Voicemail

- **CLI:** `bridge read voicemail`
- **MCP:** `apple_read` with `operation: "bridge.list_records"` and `arguments: {"collection": "voicemail.message"}`
- **Scope:** `voicemail:read`

## Record Fields

| Field | Type | Description |
| --- | --- | --- |
| `transcript_state` | string | `present`, `pending`, `missing`, `unavailable`, or `unsupported` |
| `transcript` | object *(optional)* | Decoded carrier transcript (`text`, `segments: [{text, confidence?}]`, `confidence?`) |
| `audio_state` | string | `present`, `missing`, `unavailable`, or `unsupported` |
| `audio` | object *(optional)* | Blob reference (`digest`, `size`, `state: "present"`, `mime_type`: `audio/amr` or `audio/mp4`) |

Unavailable fields are omitted rather than `null`. A voicemail may have a transcript without local audio or vice versa.

## Downloading Audio

Audio bytes are not embedded in JSON responses. Download an authorized recording using the same credentials via:

- **MCP:** `apple_read` with `operation: "bridge.read_blob"` (`digest`, `record_id`, `collection: "voicemail.message"`)
- **REST:** `GET /v1/blobs/<audio.digest>?record=<record.id>`

## Decode Budgets & Limits

Transcript archives are decoded within bounded memory limits (1 MiB cumulative plist budget, 128 KiB per observation, 4 MiB per scan). Over-budget transcripts are marked `unsupported` while keeping metadata and audio intact; excess rows in a single scan stay `pending` and enrich on subsequent scans.
