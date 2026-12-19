use super::*;
use std::{fs, time::Instant};

const CODEX: &str =
    "# retain this comment\nmodel = \"example\"\n[mcp_servers.foreign]\ncommand = \"other\"\n";
const CURSOR: &str = "{\n// preserve me\n\"mcpServers\":{\"other\":{\"command\":\"keep\"}}\n}";
const CLAUDE: &str = r#"{"theme":"dark","mcpServers":{"other":{"command":"keep"}}}"#;
const CONFIGS: [(&str, &str); 3] = [
    (".codex/config.toml", CODEX),
    (".cursor/mcp.json", CURSOR),
    (".claude.json", CLAUDE),
];

fn invoke(home: &Path, args: &[&str], input: Option<&[u8]>) -> Result<Value> {
    let mut child = Command::new(home.join(".local/bin/maana"))
        .env_clear()
        .envs(std::env::vars_os().filter(|(k, _)| k == "LLVM_PROFILE_FILE"))
        .env("HOME", home)
        .args(["--non-interactive", "--json"])
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .context("missing stdin")?
        .write_all(input.unwrap_or_default())?;
    let output = child.wait_with_output()?;
    let result: Value = serde_json::from_slice(&output.stdout)?;
    ensure!(
        result["ok"] == output.status.success(),
        "exit status disagrees with CLI envelope"
    );
    Ok(result)
}

pub(super) fn run(service: &Service, author: &str) -> Result<()> {
    let source = b"synthetic first read\n";
    let sid = service.append("welcome", 0, source)?;
    let mut times = Vec::new();
    for trial in 1..=10 {
        let temp = tempfile::tempdir()?;
        let home = temp.path().canonicalize()?;
        let client = home.join(".local/bin/maana");
        fs::create_dir_all(home.join(".local/bin"))?;
        for (path, text) in CONFIGS {
            let file = home.join(path);
            fs::create_dir_all(file.parent().context("parent")?)?;
            fs::write(file, text)?;
        }
        let ticket = invite(author)?;
        let args = [
            "init",
            "--server",
            &service.url,
            "--mode",
            "read",
            "--agent",
            "cursor",
            "--agent",
            "claude",
            "--agent",
            "codex",
            "--token-stdin",
        ];
        let start = Instant::now();
        fs::copy(binary("maana"), &client)?;
        let installed = start.elapsed();
        let init = invoke(&home, &args, Some(&ticket))?;
        let connected = start.elapsed();
        ensure!(
            init["data"]["mcp"]["tested"] == true
                && init["data"]["uploads"] == 0
                && init["data"]["service"] == false,
            "unexpected init"
        );
        let page = invoke(&home, &["read", &sid], None)?;
        ensure!(
            STANDARD.decode(
                page["data"]["content"]
                    .as_str()
                    .context("first read missing")?
            )? == source,
            "first read incorrect"
        );
        let elapsed = start.elapsed();
        times.push(elapsed);
        println!(
            "synthetic {trial}: copy {installed:?}, enrollment {:?}, total {elapsed:?}",
            connected - installed
        );
        let before: Vec<_> = CONFIGS
            .iter()
            .map(|(path, _)| fs::read(home.join(path)))
            .collect::<std::io::Result<_>>()?;
        let replacement = client.with_extension("new");
        fs::copy(binary("maana"), &replacement)?;
        fs::rename(replacement, &client)?;
        let again = invoke(&home, &args, None)?;
        ensure!(
            again["ok"] == true && again["data"]["uploads"] == 0,
            "repeat init"
        );
        for ((path, _), original) in CONFIGS.iter().zip(before) {
            ensure!(
                fs::read(home.join(path))? == original,
                "repeat init changed {path}"
            );
        }
        let invalid = home.join(".cursor/mcp.json");
        let saved = fs::read(&invalid)?;
        fs::write(&invalid, b"{incomplete")?;
        let refused = invoke(
            &home,
            &["configure", "--agent", "cursor", "--mode", "read"],
            None,
        )?;
        ensure!(
            refused["error"]["code"] == 5 && fs::read(&invalid)? == b"{incomplete",
            "corrupt config overwritten"
        );
        fs::write(invalid, saved)?;
        ensure!(invoke(&home, &["uninstall", "--apply"], None)?["data"]["uninstalled"] == true);
        ensure!(invoke(&home, &["status"], None)?["data"]["connected"] == false);
        for (path, text) in CONFIGS {
            ensure!(
                fs::read_to_string(home.join(path))?.trim() == text.trim(),
                "foreign config changed: {path}"
            );
        }
        let fresh = invoke(&home, &args, Some(&invite(author)?))?;
        ensure!(
            fresh["ok"] == true && fresh["data"]["sharing"]["enabled"] == false,
            "reinstallation must start private"
        );
    }
    let within = times.iter().filter(|t| t.as_secs() < 120).count();
    println!(
        "{within}/10 automated runs under 120 seconds. Same-build replacement, no network download or human participants."
    );
    ensure!(within >= 9, "automated setup regression");
    Ok(())
}
