//! Keep Rex and HQ wire identifiers local. Only the combined client catalog
//! carries a namespace. The original connection keeps its existing keys,
//! even when a different host supplies Today or Review.
const PREFIX: &str = "~rx.";

pub fn qualify(server: &str, id: &str) -> String {
    if server.is_empty() || id.is_empty() {
        return id.to_owned();
    }
    format!("{PREFIX}{server}~{id}")
}

fn split(id: &str) -> (&str, &str) {
    id.strip_prefix(PREFIX)
        .and_then(|rest| rest.split_once('~'))
        .filter(|(owner, _)| !owner.is_empty())
        .unwrap_or(("", id))
}

pub fn server_of(id: &str) -> &str {
    split(id).0
}

pub fn local(id: &str) -> &str {
    split(id).1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn namespacing_is_reversible_and_keeps_legacy_keys() {
        for id in ["session:123", "block:123", "abc/def", "文~字"] {
            assert_eq!(qualify("", id), id);
            let key = qualify("one", id);
            assert_ne!(key, qualify("two", id));
            assert_eq!(server_of(&key), "one");
            assert_eq!(local(&key), id);
            assert_eq!(local(&qualify("two", &key)), key);
        }
        assert_eq!(qualify("one", ""), "");
    }
}
