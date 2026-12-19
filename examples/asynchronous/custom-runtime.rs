//! Instrument a runtime adapter
//!
//! Observe supervised work without coupling a reusable application step to a particular executor.
//! From the examples directory run `cargo run --locked --quiet --features async --bin custom-runtime`.

use convee::runtime::{RuntimeError, Task, Tokio};
use convee::{Context, Runtime, step};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

// Record a metric at the executor boundary. The adapter delegates task
// ownership and timer wakeups to a real executor.
struct CountSpawns {
    inner: Tokio,
    submitted: Arc<AtomicUsize>,
}

impl Runtime for CountSpawns {
    fn spawn(&self, task: Task) -> Result<(), RuntimeError> {
        // Only successful submissions count. A rejected launch must still
        // return the original runtime error to Convee.
        self.inner.spawn(task)?;
        self.submitted.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn sleep(&self, duration: Duration) -> Task {
        self.inner.sleep(duration)
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() {
    // Supplying an adapter explicitly takes precedence over auto-detection.
    // The business function needs only its input, so its signature stays small.
    let submitted = Arc::new(AtomicUsize::new(0));
    let context = Context::new(()).with_runtime(CountSpawns {
        inner: Tokio(tokio::runtime::Handle::current()),
        submitted: Arc::clone(&submitted),
    });
    let square = step(|v: u16| u32::from(v).pow(2));

    // Direct execution needs no spawned task. Supervision must submit one.
    assert_eq!(square.run_with(&context, 5).unwrap(), 25);
    assert_eq!(submitted.load(Ordering::Relaxed), 0);
    assert_eq!(square.supervised(&context, 6).await.unwrap(), 36);
    assert_eq!(submitted.load(Ordering::Relaxed), 1);
    println!("Direct 25. Supervised 36. One task submitted.");
}
