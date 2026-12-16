//! Shared workspace tools.
pub(crate) use vectora_engine::workspace::{Workspace, contracts, is_tool};

/// Explicit operator-initiated writes. Model tools remain read-only by default.
pub(crate) fn command(args: &[String]) -> Result<(), Box<dyn std::error::Error>> {
    if let [operation, root, path, source] = args
        && operation == "preview"
    {
        let content = std::fs::read_to_string(source)?;
        let workspace = Workspace::open(std::path::Path::new(root))?;
        let (digest, diff) = workspace.preview(std::path::Path::new(path), &content)?;
        eprintln!("sha256: {digest}");
        print!("{diff}");
        return Ok(());
    }
    let [operation, root, path, expected, source, confirm] = args else {
        return Err(
            "use workspace replace <root> <relative-path> <sha256|new> <content-file> --confirm"
                .into(),
        );
    };
    if operation != "replace" || confirm != "--confirm" {
        return Err("workspace write requires explicit --confirm".into());
    }
    let content = std::fs::read_to_string(source)?;
    let workspace = Workspace::open(std::path::Path::new(root))?;
    let digest = workspace.replace(
        std::path::Path::new(path),
        (expected != "new").then_some(expected.as_str()),
        &content,
    )?;
    println!("{digest}");
    Ok(())
}
