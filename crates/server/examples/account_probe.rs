//! Check `account/account_menu` parsing against the user's own live session.
//! Prints only the parsed name/handle, whether an avatar URL was found and the
//! cached avatar file name. Never prints the cookie or the avatar URL.
//!
//! Run: cargo run -p server --example account_probe

fn cookies() -> Option<String> {
    let p = directories::ProjectDirs::from("com", "temidaradev", "kopuz")?
        .config_dir()
        .join("config.json");
    let text = std::fs::read_to_string(p).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    v.get("server")?
        .get("access_token")?
        .as_str()
        .map(|s| s.to_string())
}

#[tokio::main]
async fn main() {
    let Some(jar) = cookies() else {
        eprintln!("no session in config");
        return;
    };
    let dir = std::env::temp_dir().join("kopuz-account-probe");
    let _ = std::fs::create_dir_all(&dir);
    match server::ytmusic::account::fetch_account(&jar, &dir).await {
        Ok(acc) => {
            println!("name:        {:?}", acc.info.name);
            println!("handle:      {:?}", acc.info.handle);
            println!("avatar url:  {}", acc.info.avatar_url.is_some());
            println!("avatar file: {:?}", acc.avatar_file);
            println!("avatar err:  {:?}", acc.avatar_error);
        }
        Err(e) => println!("fetch failed: {e}"),
    }
}
