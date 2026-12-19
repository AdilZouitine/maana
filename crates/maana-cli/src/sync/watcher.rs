use super::*;
use notify::{Config, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use std::sync::mpsc;
use std::time::Duration;

pub(crate) fn watch(policy: &Policy, tick: impl FnMut() -> Result<bool>) -> Result<()> {
    let seconds = std::env::var("MAANA_SCAN_SECONDS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(900)
        .clamp(2, 900);
    follow(
        policy,
        tick,
        Duration::from_secs(seconds),
        Duration::from_secs(2),
    )
}

pub(super) fn follow(
    policy: &Policy,
    mut tick: impl FnMut() -> Result<bool>,
    poll: Duration,
    debounce: Duration,
) -> Result<()> {
    ensure!(enabled(policy), "sharing is not enabled");
    let (tx, rx) = mpsc::sync_channel(1);
    let events = tx.clone();
    let watcher = RecommendedWatcher::new(
        move |event: notify::Result<notify::Event>| {
            if needs_scan(event) {
                let _ = events.try_send(());
            }
        },
        Config::default().with_follow_symlinks(false),
    )
    .ok();
    let _watcher = register(policy, watcher, |backend, path| {
        let _ = backend.watch(path, RecursiveMode::Recursive);
    });
    // Missed registrations or notifications are recovered by periodic scans.
    loop {
        match tick() {
            Ok(false) => return Ok(()),
            Ok(true) => {}
            Err(_) => eprintln!("Maana sync failed. Run maana doctor."),
        }
        if rx.recv_timeout(poll).is_ok() {
            std::thread::sleep(debounce);
            let _ = rx.try_recv();
        }
    }
}

pub(super) fn needs_scan(event: notify::Result<notify::Event>) -> bool {
    !matches!(
        event,
        Ok(notify::Event {
            kind: EventKind::Access(_),
            ..
        })
    )
}

pub(super) fn register<W>(
    policy: &Policy,
    mut watcher: Option<W>,
    mut watch_path: impl FnMut(&mut W, &Path),
) -> Option<W> {
    if let Some(w) = &mut watcher {
        for path in policy.roots.values() {
            if path.canonicalize().is_ok_and(|p| &p == path) && path.is_dir() {
                watch_path(w, path);
            }
        }
    }
    watcher
}

#[test]
fn unavailable_backend_leaves_polling_active() {
    assert!(register(&Policy::default(), None::<()>, |_, _| {}).is_none());
}
