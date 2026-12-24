use super::*;

pub(super) fn fill_codex_url(table: &mut toml_edit::Table, url: &str, wiring: &Wiring) {
    fill_codex_url_like(table, url, wiring);
}

pub(super) fn fill_codex_url_like(
    table: &mut dyn toml_edit::TableLike,
    url: &str,
    wiring: &Wiring,
) {
    table.insert("url", toml_edit::value(url));
    match &wiring.literal_token {
        Some(token) => {
            let mut headers = toml_edit::InlineTable::new();
            headers.insert("Authorization", format!("Bearer {token}").into());
            table.insert("http_headers", toml_edit::value(headers));
        }
        None => {
            table.insert("bearer_token_env_var", toml_edit::value(TOKEN_ENV));
        }
    }
}
