//! Explicit, optional Services commands. Credentials are read from a host-owned file.
use engine_services::services::{
    CredentialConsent, LibraryKind, LibraryStore, LocalSyncStore, McpRegistry, ResourceKey,
    ResourceKind, ServicesClient, SqliteSyncStore,
};
use std::{env, error::Error, path::PathBuf, time::Duration};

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
fn client() -> Result<ServicesClient, Box<dyn Error>> {
    let token_path = PathBuf::from(required("ENGINE_SERVICES_TOKEN_FILE")?);
    let metadata = std::fs::metadata(&token_path)?;
    if !metadata.is_file() || metadata.len() > 4096 {
        return Err("invalid token file".into());
    }
    let token = std::fs::read_to_string(token_path)?;
    Ok(ServicesClient::new(
        &required("ENGINE_SERVICES_URL")?,
        token.trim().into(),
        Duration::from_secs(30),
    )?)
}

async fn resources(args: &[String]) -> Result<(), Box<dyn Error>> {
    let client = client()?;
    let account = required("ENGINE_SERVICES_ACCOUNT_ID")?;
    if client.account().await?.id != account {
        return Err("Services account mismatch".into());
    }
    let scope = env::var("ENGINE_SERVICES_REMOTE_SCOPE").unwrap_or_else(|_| "account".into());
    if args.first().map(String::as_str) == Some("list") && args.len() == 1 {
        println!(
            "{}",
            serde_json::to_string_pretty(&client.resource_revisions(&scope).await?)?
        );
        return Ok(());
    }
    let operation = args
        .first()
        .ok_or("resources requires an operation")?
        .as_str();
    let kind = match args.get(1).map(String::as_str) {
        Some("skills") => ResourceKind::Skills,
        Some("mcp") => ResourceKind::Mcp,
        Some("memory-buckets") => ResourceKind::MemoryBuckets,
        Some("credentials") => ResourceKind::Credentials,
        _ => return Err("invalid resource kind".into()),
    };
    let id = args.get(2).ok_or("resource id required")?;
    let consent = if args.last().is_some_and(|s| s == "--credential-consent") {
        CredentialConsent::Include
    } else {
        CredentialConsent::Exclude
    };
    let n = args.len() - usize::from(consent == CredentialConsent::Include);
    match operation {
        "push" if n == 5 => {
            let expected = args[3].parse()?;
            let path = PathBuf::from(&args[4]);
            if std::fs::metadata(&path)?.len() > 8 * 1024 * 1024 { return Err("resource too large".into()); }
            let bytes = std::fs::read(path)?;
            println!("{}", client.put_resource(&scope, kind, id, expected, bytes, consent).await?);
        }
        "pull" if n == 5 => {
            let revision = if args[3] == "latest" { None } else { Some(args[3].parse()?) };
            let bytes = client.fetch_resource(&scope, kind, id, revision, consent).await?;
            use std::io::Write;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut output = options.open(&args[4])?;
            output.write_all(&bytes)?;
            output.sync_all()?;
        }
        "delete" if n == 4 => {
            println!("{}", client.delete_resource(&scope, kind, id, args[3].parse()?, consent).await?);
        }
        _ => return Err("use resources list|push <kind> <id> <revision> <file>|pull <kind> <id> <revision|latest> <new-file>|delete <kind> <id> <revision> [--credential-consent]".into()),
    }
    Ok(())
}

async fn sync(args: &[String]) -> Result<(), Box<dyn Error>> {
    let account = required("ENGINE_SERVICES_ACCOUNT_ID")?;
    let remote_scope =
        env::var("ENGINE_SERVICES_REMOTE_SCOPE").unwrap_or_else(|_| "account".into());
    let scope = serde_json::to_string(&(&account, &remote_scope))?;
    let mut store =
        SqliteSyncStore::open(&PathBuf::from(required("ENGINE_SERVICES_SYNC_DB")?), &scope)?;
    let operation = args
        .first()
        .map(String::as_str)
        .ok_or("sync requires an operation")?;
    if operation == "run" && args.len() == 1 {
        let client = client()?;
        if client.account().await?.id != account {
            return Err("Services account mismatch".into());
        }
        let report = client
            .sync_resources(&remote_scope, &mut store, CredentialConsent::Exclude)
            .await?;
        println!(
            "applied: {:?}\nconflicts: {:?}",
            report.applied, report.conflicts
        );
        return Ok(());
    }
    if operation == "stage-mcp" && args.len() == 1 {
        let registry = McpRegistry::open(&PathBuf::from(required("ENGINE_SERVICES_REGISTRY_DB")?))?;
        println!("staged: {}", store.stage_mcp(&registry, &scope)?);
        return Ok(());
    }
    if operation == "activate-mcp"
        && args.get(1).is_some_and(|a| a == "--consent")
        && (args.len() == 2 || (args.len() == 3 && args[2] == "--allow-process"))
    {
        let mut registry =
            McpRegistry::open(&PathBuf::from(required("ENGINE_SERVICES_REGISTRY_DB")?))?;
        println!(
            "activated: {}",
            store.activate_mcp(&mut registry, &scope, true, args.len() == 3)?
        );
        return Ok(());
    }
    if operation == "stage-skills" && args.len() == 1 {
        let skills = engine_services::skill_store::SqliteSkillStore::open(
            &PathBuf::from(required("ENGINE_SERVICES_SKILL_DB")?),
            Default::default(),
        )?;
        println!("staged: {}", store.stage_skills(&skills, &scope)?);
        return Ok(());
    }
    if operation == "activate-skills" && args.len() == 2 && args[1] == "--consent" {
        let mut skills = engine_services::skill_store::SqliteSkillStore::open(
            &PathBuf::from(required("ENGINE_SERVICES_SKILL_DB")?),
            ["services-sync".to_owned()].into_iter().collect(),
        )?;
        println!(
            "activated: {}",
            store.activate_skills(&mut skills, &scope, "services-sync", true)?
        );
        return Ok(());
    }
    if operation == "list" && args.len() == 1 {
        println!("{:?}", store.snapshot()?);
        return Ok(());
    }
    let kind = match args.get(1).map(String::as_str) {
        Some("skills") => ResourceKind::Skills,
        Some("mcp") => ResourceKind::Mcp,
        Some("memory-buckets") => ResourceKind::MemoryBuckets,
        _ => return Err("sync supports skills, mcp and memory-buckets".into()),
    };
    let key = ResourceKey {
        kind,
        id: args.get(2).ok_or("resource id required")?.clone(),
    };
    match operation {
        "put" if args.len() == 4 => {
            let path = PathBuf::from(&args[3]);
            if std::fs::metadata(&path)?.len() > 8 * 1024 * 1024 { return Err("resource too large".into()); }
            let bytes = std::fs::read(path)?;
            let snapshot = store.snapshot()?;
            if snapshot.contains_key(&key) { return Err("resource exists; remove explicitly before replacing".into()); }
            if !store.compare_and_set(&key, None, Some(&bytes))? { return Err("resource changed".into()); }
        }
        "get" if args.len() == 4 => {
            let bytes = store.read(&key)?.ok_or("resource not found")?;
            use std::io::Write;
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600); }
            let mut file = options.open(&args[3])?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        "remove" if args.len() == 3 => {
            let snapshot = store.snapshot()?;
            let digest = snapshot.get(&key).ok_or("resource not found")?;
            if !store.compare_and_set(&key, Some(digest), None)? { return Err("resource changed".into()); }
        }
        _ => return Err("use sync run|list|put <kind> <id> <file>|get <kind> <id> <new-file>|remove <kind> <id>".into()),
    }
    Ok(())
}

async fn session_command(args: &[String]) -> Result<(), Box<dyn Error>> {
    let path = PathBuf::from(required("ENGINE_SERVICES_TOKEN_FILE")?);
    match args {
        [command, email] if command == "login" => {
            use std::io::{Read, Write};
            if path.exists() {
                return Err("token file already exists; log out first".into());
            }
            let mut password = String::new();
            std::io::stdin().take(4098).read_to_string(&mut password)?;
            let password = password.trim_end_matches(['\r', '\n']);
            let url = required("ENGINE_SERVICES_URL")?;
            let session =
                ServicesClient::login(&url, email, password, Duration::from_secs(30)).await?;
            let result = (|| -> std::io::Result<()> {
                let mut options = std::fs::OpenOptions::new();
                options.write(true).create_new(true);
                #[cfg(unix)]
                {
                    use std::os::unix::fs::OpenOptionsExt;
                    options.mode(0o600);
                }
                let mut file = options.open(&path)?;
                file.write_all(session.session_token.as_bytes())?;
                file.sync_all()
            })();
            if let Err(error) = result {
                if let Ok(client) =
                    ServicesClient::new(&url, session.session_token, Duration::from_secs(30))
                {
                    let _ = client.logout().await;
                }
                return Err(error.into());
            }
            println!("Sessão criada até {}", session.expires_at);
        }
        [command] if command == "logout" => {
            client()?.logout().await?;
            std::fs::remove_file(path)?;
            println!("Sessão revogada");
        }
        [command, flag] if command == "logout" && flag == "--local-only" => {
            std::fs::remove_file(path)?;
            println!("Credencial local removida. A sessão remota pode continuar válida.");
        }
        _ => return Err("use login <email> (senha via stdin)|logout [--local-only]".into()),
    }
    Ok(())
}

pub async fn run(args: &[String]) -> Result<(), Box<dyn Error>> {
    if matches!(args.first().map(String::as_str), Some("login" | "logout")) {
        return session_command(args).await;
    }
    if args.first().map(String::as_str) == Some("sync") {
        return sync(&args[1..]).await;
    }
    if args.first().map(String::as_str) == Some("devices") {
        let client = client()?;
        let account = required("ENGINE_SERVICES_ACCOUNT_ID")?;
        if client.account().await?.id != account {
            return Err("Services account mismatch".into());
        }
        match args.get(1).map(String::as_str) {
            Some("list") if args.len() == 2 => println!(
                "{}",
                serde_json::to_string_pretty(&client.devices().await?)?
            ),
            Some("enroll") if args.len() == 5 => {
                let key: serde_json::Value = serde_json::from_slice(&std::fs::read(&args[4])?)?;
                println!(
                    "{}",
                    serde_json::to_string_pretty(
                        &client.enroll_device(&args[2], &args[3], &key).await?
                    )?
                );
            }
            Some("revoke") if args.len() == 3 => client.revoke_device(&args[2]).await?,
            _ => {
                return Err(
                    "use devices list|enroll <uuid> <name> <public-jwk-file>|revoke <uuid>".into(),
                );
            }
        }
        return Ok(());
    }
    if args.first().map(String::as_str) == Some("resources") {
        return resources(&args[1..]).await;
    }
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
    let client = client()?;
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
