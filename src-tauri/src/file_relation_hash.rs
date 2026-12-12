/// Canonical file relations take a bare, 64-digit SHA-256.
pub(crate) fn valid(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|byte| byte.is_ascii_hexdigit())
}
