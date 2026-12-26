//! Trial only, not to merge: starts the engine again and again and counts those without a hello.
#[allow(dead_code, unused_imports)]
mod molly;

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

#[test]
fn starts() {
    let number = |name: &str, or: usize| std::env::var(name).ok().and_then(|n| n.parse().ok()).unwrap_or(or);
    let (starts, at_once) = (number("STARTS", 20), number("AT_ONCE", 4));
    let mode = std::env::var("MOLLY_TRIAL").unwrap_or_else(|_| "new".into());
    let (next, failed) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    std::panic::set_hook(Box::new(|_| {}));
    let began = std::time::Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..at_once {
            scope.spawn(|| {
                while next.fetch_add(1, Ordering::Relaxed) < starts {
                    if let Err(why) = std::panic::catch_unwind(|| drop(molly::start())) {
                        failed.lock().unwrap().push(why.downcast_ref::<String>().cloned().unwrap_or_default());
                    }
                }
            });
        }
    });
    let _ = std::panic::take_hook();
    let failed = failed.into_inner().unwrap();
    for (n, why) in failed.iter().take(3).enumerate() {
        println!("FAILED START {} of {mode}: {why}", n + 1);
    }
    println!("STARTS {mode}: {starts}, {at_once} at once, without a hello: {}, in {:?}", failed.len(), began.elapsed());
}
