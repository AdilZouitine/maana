use loom::sync::Arc;
use loom::sync::atomic::{AtomicUsize, Ordering};
use loom::thread;

#[test]
fn increments_survive_every_order() {
    loom::model(|| {
        let count = Arc::new(AtomicUsize::new(0));
        let peer = Arc::clone(&count);
        let handle = thread::spawn(move || peer.fetch_add(1, Ordering::Relaxed));
        count.fetch_add(1, Ordering::Relaxed);
        handle.join().unwrap();
        assert_eq!(count.load(Ordering::Relaxed), 2);
    });
}
