//! Points at which a test can stop the process. In the program they do nothing.

#[cfg(not(test))]
pub(crate) fn point() {}

#[cfg(test)]
pub(crate) use testing::point;

#[cfg(test)]
pub(crate) mod testing {
    use std::env;
    use std::os::unix::process::ExitStatusExt;
    use std::path::{Path, PathBuf};
    use std::process::{self, Command, Output};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::thread;
    use std::time::Duration;

    const STOP_AT: &str = "CHUT_TEST_STOP_AT";
    const CHILD_DIR: &str = "CHUT_TEST_DIR";
    const SIGKILL: i32 = 9;

    static PASSED: AtomicUsize = AtomicUsize::new(0);

    /// Kills this process if it is a child told to stop at this point.
    pub(crate) fn point() {
        let Ok(stop_at) = env::var(STOP_AT) else {
            return;
        };
        let stop_at: usize = stop_at.parse().expect("a number");
        if PASSED.fetch_add(1, Ordering::SeqCst) + 1 == stop_at {
            // A real SIGKILL: no destructor runs, and no core dump is written.
            Command::new("kill")
                .args(["-KILL", &process::id().to_string()])
                .status()
                .expect("kill can be run");
            loop {
                thread::sleep(Duration::from_secs(1));
            }
        }
    }

    /// The directory to work in, if this process is a child.
    pub(crate) fn child_dir() -> Option<PathBuf> {
        env::var_os(CHILD_DIR).map(PathBuf::from)
    }

    /// Runs the test `name` in a new process and returns what it leaves.
    pub(crate) fn child_output(name: &str, dir: &Path, stop_at: usize) -> Output {
        Command::new(env::current_exe().expect("own path"))
            .args(["--exact", name])
            .env(CHILD_DIR, dir)
            .env(STOP_AT, stop_at.to_string())
            .output()
            .expect("the child can be started")
    }

    /// Runs the test `name` in a new process that is killed at its `stop_at`th
    /// point. Returns whether it finished because it has fewer points than that.
    pub(crate) fn child_finishes(name: &str, dir: &Path, stop_at: usize) -> bool {
        let output = child_output(name, dir, stop_at);
        let text = String::from_utf8_lossy(&output.stdout);
        if output.status.success() {
            assert!(text.contains("1 passed"), "no test is named {name}");
            return true;
        }
        assert_eq!(
            output.status.signal(),
            Some(SIGKILL),
            "the child failed by itself:\n{text}"
        );
        false
    }
}
