#![allow(clippy::unwrap_used)]

use ab_native::typedstream;
use std::path::Path;

#[test]
fn swift_fixture_parity() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../lab/fixtures/messages");
    for line in include_str!("../../parity/typedstream.jsonl").lines() {
        let vector: serde_json::Value = serde_json::from_str(line).unwrap();
        let name = vector["fixture"].as_str().unwrap();
        let bytes = std::fs::read(root.join(name)).unwrap();
        let body = typedstream::decode(&bytes);
        assert_eq!(
            serde_json::to_value(&body).unwrap(),
            vector["body"],
            "{name}"
        );
    }
}

#[test]
fn every_synthetic_truncation_is_undecoded() {
    let data = include_bytes!("../../../../../lab/fixtures/messages/synthetic.typedstream");
    for n in 0..data.len() {
        let body = typedstream::decode(&data[..n]);
        assert_eq!(body.decode_status, "undecoded", "length {n}");
        assert!(body.text.is_none());
        assert_eq!(
            body.raw_body_digest,
            Some(ab_native::body_digest(&data[..n]))
        );
    }
}

#[test]
fn large_text_and_run_lengths_decode_as_unsigned_integers() {
    let fixture = include_bytes!("../../../../../lab/fixtures/messages/synthetic.typedstream");
    let payload = b"[ab-test decoder] ";
    let start = fixture
        .windows(payload.len())
        .position(|part| part == payload)
        .unwrap();
    let run = b"iI\x01\x12";
    let run_start = fixture
        .windows(run.len())
        .position(|part| part == run)
        .unwrap();
    let extra = 40_000_u16;
    let mut archive = fixture[..start - 1].to_vec();
    archive.push(0x81);
    archive.extend((extra + 49).to_le_bytes());
    archive.extend(std::iter::repeat_n(b'x', usize::from(extra)));
    archive.extend(&fixture[start..run_start + 3]);
    archive.push(0x81);
    archive.extend((extra + 18).to_le_bytes());
    archive.extend(&fixture[run_start + 4..]);
    let decoded = typedstream::decode(&archive);
    assert_eq!(decoded.decode_status, "decoded");
    assert_eq!(decoded.parts[0].utf16_length, usize::from(extra + 18));
    assert!(
        decoded
            .text
            .unwrap()
            .starts_with(&"x".repeat(usize::from(extra)))
    );

    archive.splice(
        start - 1..start + 2,
        [0x83]
            .into_iter()
            .chain(u64::from(extra + 49).to_le_bytes()),
    );
    assert_eq!(typedstream::decode(&archive).decode_status, "decoded");
}
