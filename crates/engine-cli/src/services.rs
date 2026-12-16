//! Explicit, optional Services commands. Credentials are read from a host-owned file.
use std::{env, error::Error, path::PathBuf, time::Duration};
use vectora_engine::services::{LibraryKind, LibraryStore, McpRegistry, ServicesClient};

fn required(name: &str) -> Result<String, Box<dyn Error>> {
    env::var(name)
        .ok()
        .filter(|v| !v.trim().is_empty())
        .ok_or_else(|| format!("configure {name}").into())
}
fn kind(value: &str) -> Result<LibraryKind, Box<dyn Error>> {
    match value {
        "skills" => Ok(LibraryKind::Skills),
        "mcp" => Ok(LibraryKind::Mcp),
        "memory-buckets" => Ok(LibraryKind::MemoryBuckets),
        _ => Err("use skills, mcp ou memory-buckets".into()),
    }
}
pub async fn run(args: &[String]) -> Result<(), Box<dyn Error>> {
    let scope = required("ENGINE_SERVICES_SCOPE")?;
    let account = required("ENGINE_SERVICES_ACCOUNT_ID")?;
    let scope = serde_json::to_string(&(&scope, &account))?;
    let directory = PathBuf::from(required("ENGINE_SERVICES_LIBRARY_DIR")?);
    if args.first().map(String::as_str) == Some("installed") {
        println!(
            "{}",
            serde_json::to_string_pretty(&LibraryStore::new(directory)?.list(&scope)?)?
        );
        return Ok(());
    }
    if args.first().map(String::as_str) == Some("mcp-list") {
        let database = PathBuf::from(required("ENGINE_SERVICES_REGISTRY_DB")?);
        println!(
            "{}",
            serde_json::to_string_pretty(&McpRegistry::open(&database)?.list(&scope)?)?
        );
        return Ok(());
    }
    let token_path = PathBuf::from(required("ENGINE_SERVICES_TOKEN_FILE")?);
    let metadata = std::fs::metadata(&token_path)?;
    if !metadata.is_file() || metadata.len() > 4096 {
        return Err("invalid token file".into());
    }
    let token = std::fs::read_to_string(token_path)?;
    let client = ServicesClient::new(
        &required("ENGINE_SERVICES_URL")?,
        token.trim().into(),
        Duration::from_secs(30),
    )?;
    match args.first().map(String::as_str) {
        Some("account") => println!("{}", serde_json::to_string_pretty(&client.account().await?)?),
        Some("organizations") => println!("{}", serde_json::to_string_pretty(&client.organizations().await?)?),
        Some("list") => {
            let k = kind(args.get(1).ok_or("list requires kind")?)?;
            println!("{}", serde_json::to_string_pretty(&client.list(k, args.get(2).map(String::as_str)).await?)?);
        }
        Some("mcp-register") => {
            let slug = args.get(1).ok_or("mcp-register requires slug")?;
            let allow_process = args.get(2).is_some_and(|arg| arg == "--allow-process");
            if args.len() > if allow_process { 3 } else { 2 } {
                return Err("use mcp-register <slug> [--allow-process]".into());
            }
            if client.account().await?.id != account { return Err("Services account mismatch".into()); }
            let item = client.item(LibraryKind::Mcp, slug).await?;
            let database = PathBuf::from(required("ENGINE_SERVICES_REGISTRY_DB")?);
            let registration = McpRegistry::open(&database)?.install(&scope, &item.entry, allow_process)?;
            println!("{}", serde_json::to_string_pretty(&registration)?);
        }
        Some("install") => {
            let k = kind(args.get(1).ok_or("install requires kind")?)?;
            let slug = args.get(2).ok_or("install requires slug")?;
            let wanted = args.get(3).ok_or("install requires version")?;
            if client.account().await?.id != account { return Err("Services account mismatch".into()); }
            let item = client.item(k, slug).await?;
            let version = item.versions.into_iter().find(|v| &v.version == wanted && v.status == "ready")
                .ok_or("version unavailable")?;
            let checksum = version.checksum.as_deref().ok_or("version has no checksum")?;
            let bytes = client.download(k, slug, wanted, checksum).await?;
            let installed = LibraryStore::new(directory)?.install(&scope, &item.entry, &version, &bytes)?;
            println!("{}", serde_json::to_string_pretty(&installed)?);
        }
        _ => return Err("use services account|organizations|list <kind>|install <kind> <slug> <version>|installed|mcp-register <slug> [--allow-process]|mcp-list".into()),
    }
    Ok(())
}
