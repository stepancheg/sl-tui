use std::process::Stdio;

use tokio::process::Command;

pub(crate) async fn run_command(argv: Vec<String>) -> Option<Vec<u8>> {
    let (program, args) = argv.split_first()?;
    let output = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .env_remove("FORCE_COLOR")
        .env("NO_COLOR", "1")
        .output()
        .await
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(output.stdout)
}
