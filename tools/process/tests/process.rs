use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::Result;
use proptest::prelude::*;
use rmcp::{ServiceExt, model::CallToolRequestParams, transport::TokioChildProcess};

const PROBE: &str = env!("CARGO_BIN_EXE_process-probe");

#[test]
fn detects_terminal_and_pipe() -> Result<()> {
    let tty = nix::pty::openpty(None, None)?;
    for (input, expected) in [
        (Stdio::from(tty.slave), "interactive\n"),
        (Stdio::piped(), "batch\n"),
    ] {
        let output = Command::new(PROBE).arg("tty").stdin(input).output()?;
        assert!(output.status.success());
        assert_eq!(output.stdout, expected.as_bytes());
    }
    Ok(())
}

#[tokio::test]
async fn sdk_negotiates_and_rejects_unknown_tool() -> Result<()> {
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut command = tokio::process::Command::new(PROBE);
        command.arg("mcp").env_clear().kill_on_drop(true);
        let mut client = ().serve(TokioChildProcess::new(command)?).await?;
        let tools = client.list_all_tools().await?;
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, "ping");

        let reply = client.call_tool(CallToolRequestParams::new("ping")).await?;
        assert!(!reply.is_error.unwrap_or_default());
        assert_eq!(reply.content.len(), 1);
        assert_eq!(
            reply.content[0]
                .as_text()
                .expect("expected text reply")
                .text,
            "pong"
        );
        let refused = client
            .call_tool(CallToolRequestParams::new("unknown"))
            .await?;
        assert_eq!(refused.is_error, Some(true));
        client.close().await?;
        Ok(())
    })
    .await?
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]
    #[test]
    fn counter_transitions_never_underflow(script in "[+0-]{1,48}") {
        let actions = format!("{script}0-");
        let output = Command::new(PROBE).args(["counter", &actions]).output()?;
        prop_assert!(output.status.success());
        let values = std::str::from_utf8(&output.stdout)?
            .lines()
            .map(str::parse::<u32>)
            .collect::<Result<Vec<_>, _>>()?;
        prop_assert_eq!(values.len(), actions.len());
        prop_assert!(values.ends_with(&[0, 0]));

        let mut before = 0;
        for (command, after) in actions.bytes().zip(values) {
            match command {
                b'+' => prop_assert_eq!(after, before + 1),
                b'-' if before > 0 => prop_assert_eq!(after + 1, before),
                _ => prop_assert_eq!(after, 0),
            }
            before = after;
        }
    }
}
