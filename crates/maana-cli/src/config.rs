use crate::state::{self, home};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::{env, fs, path::PathBuf};
use toml_edit::{DocumentMut, Item, Table};

pub struct Edit {
    pub agent: String,
    pub path: PathBuf,
    before: Option<String>,
    after: String,
}
impl Edit {
    pub fn changed(&self) -> bool {
        self.before.as_deref().unwrap_or_default() != self.after
    }
    pub fn apply(&self) -> Result<()> {
        if !self.changed() {
            return Ok(());
        }
        let current = read(&self.path)?;
        ensure!(current == self.before, "configuration changed concurrently");
        state::write(&self.path, self.after.as_bytes())?;
        self.verify()
    }

    fn verify(&self) -> Result<()> {
        if read(&self.path)?.as_deref() != Some(&self.after) {
            bail!("configuration changed during update")
        }
        Ok(())
    }
}
fn read(path: &std::path::Path) -> Result<Option<String>> {
    state::validate_path(path)?;
    if !path.try_exists()? {
        return Ok(None);
    }
    ensure!(
        path.metadata()?.len() <= 8 * 1024 * 1024,
        "configuration too large"
    );
    Ok(Some(
        fs::read_to_string(path).context("cannot read agent configuration")?,
    ))
}

pub fn path(agent: &str) -> Result<PathBuf> {
    let home = home()?;
    match agent {
        "codex" => Ok(env::var_os("CODEX_HOME")
            .map(PathBuf::from)
            .unwrap_or(home.join(".codex"))
            .join("config.toml")),
        "cursor" => Ok(home.join(".cursor/mcp.json")),
        "claude" | "claude-code" => Ok(home.join(".claude.json")),
        _ => Err(crate::failure(2, "choose cursor, claude or codex")),
    }
}

pub fn plan(agent: &str, remove: bool) -> Result<Edit> {
    let path = path(agent)?;
    let before = read(&path)?;
    let binary = env::current_exe()?.canonicalize()?;
    let command = binary.to_str().context("non-UTF8 executable name")?;
    let after = edit(
        agent,
        before.as_deref().unwrap_or_default(),
        command,
        remove,
    )?;
    Ok(Edit {
        agent: agent.into(),
        path,
        before,
        after,
    })
}

fn edit(agent: &str, input: &str, command: &str, remove: bool) -> Result<String> {
    if input.is_empty() && remove {
        return Ok(String::new());
    }
    if agent == "codex" {
        let mut doc = input
            .parse::<DocumentMut>()
            .map_err(|_| crate::failure(5, "invalid Codex TOML"))?;
        if !doc.contains_key("mcp_servers") {
            if remove {
                return Ok(input.into());
            }
            let mut table = Table::new();
            table.set_implicit(true);
            doc["mcp_servers"] = Item::Table(table);
        }
        let servers = doc["mcp_servers"]
            .as_table_mut()
            .context("invalid Codex mcp_servers")?;
        if let Some(entry) = servers.get("maana") {
            let t = entry.as_table_like().context("maana entry occupied")?;
            ensure!(
                t.len() == 2
                    && t.get("command").and_then(Item::as_str) == Some(command)
                    && t.get("args").and_then(Item::as_array).is_some_and(
                        |a| a.len() == 1 && a.get(0).and_then(|v| v.as_str()) == Some("mcp")
                    ),
                "maana entry occupied"
            );
            if !remove {
                return Ok(input.into());
            }
            servers.remove("maana");
        } else if !remove {
            let mut table = Table::new();
            table["command"] = toml_edit::value(command);
            let mut args = toml_edit::Array::new();
            args.push("mcp");
            table["args"] = toml_edit::value(args);
            servers.insert("maana", Item::Table(table));
        } else {
            return Ok(input.into());
        }
        return Ok(doc.to_string());
    }
    let input = if input.is_empty() { "{}" } else { input };
    let mut doc: Value =
        json5::from_str(input).map_err(|_| crate::failure(5, "invalid agent JSON"))?;
    let root = doc.as_object_mut().context("expected a JSON object")?;
    let entry = json!({"command":command,"args":["mcp"]});
    let key = "mcpServers";
    let exists = root.contains_key(key);
    if !exists && remove {
        return Ok(input.into());
    }
    let servers = root
        .entry(key)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .context("invalid mcpServers")?;
    let encoded = format!("\"maana\":{entry}");
    // Insert at the start of the target object. Removal only splices our own entry.
    let mut output = input.to_string();
    if let Some(previous) = servers.get("maana") {
        ensure!(previous == &entry, "maana entry occupied");
        if !remove {
            return Ok(output);
        }
        servers.remove("maana");
        let index = input
            .find(&encoded)
            .context("edited maana entry, remove manually")?;
        let mut end = index + encoded.len();
        if input.as_bytes().get(end) == Some(&b',') {
            end += 1;
        }
        output.replace_range(index..end, "");
    } else if remove {
        return Ok(output);
    } else {
        let mut insert = encoded;
        if !servers.is_empty() {
            insert.push(',');
        }
        servers.insert("maana".into(), entry);
        let start = if exists {
            let index = input
                .find("\"mcpServers\"")
                .context("expected quoted mcpServers key")?;
            index + "\"mcpServers\"".len()
        } else {
            insert = format!("\"mcpServers\":{{{insert}}}");
            if root.len() > 1 {
                insert.push(',')
            }
            0
        };
        let pos = start + input[start..].find('{').context("invalid object")? + 1;
        output.insert_str(pos, &insert);
    }
    let updated: Value = json5::from_str(&output)
        .map_err(|_| crate::failure(5, "cannot preserve JSON configuration"))?;
    ensure!(
        updated == doc,
        "cannot safely modify ambiguous configuration"
    );
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn refuses_to_confirm_an_edit_replaced_by_another_writer() -> Result<()> {
        let home = tempfile::tempdir()?;
        let change = Edit {
            agent: "cursor".into(),
            path: home.path().join("mcp.json"),
            before: None,
            after: edit("cursor", "{}", "/bin/maana", false)?,
        };
        change.apply()?;
        let installed: Value = serde_json::from_str(&fs::read_to_string(&change.path)?)?;
        assert_eq!(installed["mcpServers"]["maana"]["args"], json!(["mcp"]));
        fs::write(&change.path, r#"{"editor":true}"#)?;
        assert_eq!(
            change
                .verify()
                .err()
                .context("foreign replacement was accepted")?
                .to_string(),
            "configuration changed during update"
        );
        assert_eq!(fs::read_to_string(&change.path)?, r#"{"editor":true}"#);
        Ok(())
    }

    #[test]
    fn preserves_settings_and_comments() -> Result<()> {
        for (agent, original) in [
            (
                "cursor",
                "{ // notes\n\"mcpServers\":{\"other\":{}},\"setting\":true}",
            ),
            ("claude", "{\"setting\":true}"),
            (
                "codex",
                "# notes\nsetting=true\n[mcp_servers.other]\ncommand='other'\n",
            ),
        ] {
            let first = edit(agent, original, "/bin/maana", false)?;
            assert_eq!(edit(agent, &first, "/bin/maana", false)?, first);
            assert!(edit(agent, &first, "/foreign", true).is_err());
            let removed = edit(agent, &first, "/bin/maana", true)?;
            assert!(removed.contains("setting") && !removed.contains("/bin/maana"));
            if original.contains("notes") {
                assert!(removed.contains("notes"))
            }
            assert!(edit(agent, "{INVALID", "/bin/maana", false).is_err());
        }
        Ok(())
    }
    #[test]
    fn removal_never_creates_entries_or_overwrites_concurrent_edits() -> Result<()> {
        for (agent, input) in [
            ("cursor", ""),
            ("cursor", "{}"),
            ("cursor", r#"{"mcpServers":{}}"#),
            ("codex", "other=1"),
            ("codex", "[mcp_servers.other]\ncommand='other'"),
        ] {
            assert_eq!(edit(agent, input, "/bin/maana", true)?, input);
        }
        let root = tempfile::tempdir()?;
        let path = root.path().join("config");
        let change = Edit {
            agent: "cursor".to_string(),
            path: path.clone(),
            before: None,
            after: "{}".to_string(),
        };
        fs::write(&path, "user edit")?;
        assert!(change.apply().is_err());
        assert_eq!(fs::read_to_string(&path)?, "user edit");
        let unchanged = Edit {
            before: Some("{}".to_string()),
            ..change
        };
        unchanged.apply()?;
        assert_eq!(fs::read_to_string(&path)?, "user edit");
        fs::File::create(&path)?.set_len(8 * 1024 * 1024 + 1)?;
        assert!(read(&path).is_err());
        Ok(())
    }
}
