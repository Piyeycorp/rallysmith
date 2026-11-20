//! Canonical UUIDs for Rallysmith identities, separate from display metadata.
use super::*;

pub(crate) fn valid(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 36
        && bytes.iter().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                *byte == b'-'
            } else {
                byte.is_ascii_digit() || (b'a'..=b'f').contains(byte)
            }
        })
        && matches!(bytes[14], b'4' | b'8')
        && matches!(bytes[19], b'8' | b'9' | b'a' | b'b')
}

fn formatted(mut bytes: [u8; 16], version: u8) -> String {
    bytes[6] = (bytes[6] & 0x0f) | (version << 4);
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let text = hex::encode(bytes);
    format!(
        "{}-{}-{}-{}-{}",
        &text[..8],
        &text[8..12],
        &text[12..16],
        &text[16..20],
        &text[20..]
    )
}

pub(crate) fn random() -> Result<String, getrandom::Error> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes)?;
    Ok(formatted(bytes, 4))
}

/// RFC 9562 UUIDv8 for stable host scopes and operation references.
/// Callers supply host identity, existing UUIDs or sequence numbers, never display content.
pub(crate) fn stable(scope: &[u8]) -> String {
    let digest = Sha256::digest(scope);
    let mut bytes = [0; 16];
    bytes.copy_from_slice(&digest[..16]);
    formatted(bytes, 8)
}

#[derive(Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub(crate) struct Generate {
    pub count: u8,
}

pub(crate) fn generate(request: Generate) -> Value {
    if !(1..=32).contains(&request.count) {
        return error("invalid_request");
    }
    let ids = (0..request.count)
        .map(|_| random())
        .collect::<Result<Vec<_>, _>>();
    match ids {
        Ok(ids) => json!({"ok":true,"ids":ids}),
        Err(_) => error("id_generation_unavailable"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uuids_are_canonical_and_legacy_ids_are_rejected() {
        let random = random().unwrap();
        let stable = stable(b"a host scope independent of display names");
        assert!(valid(&random));
        assert!(valid(&stable));
        assert_eq!(random.as_bytes()[14], b'4');
        assert_eq!(stable.as_bytes()[14], b'8');
        for invalid in [
            "artifact-hello-mwbn0377-qtdf9sc3",
            "message-hello-mwbn0377-qtdf9sc3",
            "p-0123456789abcdef",
            "",
            "00000000-0000-0000-0000-000000000000",
        ] {
            assert!(!valid(invalid));
        }
    }
}
