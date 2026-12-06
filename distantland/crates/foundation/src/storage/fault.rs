//! Minimal process-interruption hooks for representative storage integration tests.
//!
//! Hooks are compiled into production builds and remain inert unless the environment arms one.

use std::sync::OnceLock;

const FAULT_EXIT_CODE: i32 = 42;
const FAULT_EXIT_ENV: &str = "TES3_DL_FAULT_EXIT";

const NAMED_POINTS: [&str; 2] = ["after_state_invalidation", "mid_terrain_dds"];

fn is_named_point(point: &str) -> bool {
    NAMED_POINTS.contains(&point)
}

/// The point named by the environment, ignoring any value that is not a retained point.
fn armed_point() -> Option<&'static str> {
    static ARMED: OnceLock<Option<String>> = OnceLock::new();
    ARMED
        .get_or_init(|| std::env::var(FAULT_EXIT_ENV).ok().filter(|point| is_named_point(point)))
        .as_deref()
}

/// Exits with the stable injected-fault code when `point` is armed.
pub fn exit_if_requested(point: &str) {
    debug_assert!(is_named_point(point), "unknown fault point {point}");
    if armed_point() == Some(point) {
        std::process::exit(FAULT_EXIT_CODE);
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use super::*;

    #[test]
    fn only_retained_points_are_named() {
        assert!(is_named_point("mid_terrain_dds"));
        assert!(is_named_point("after_state_invalidation"));
        assert!(!is_named_point("after_intent"));
    }

    #[test]
    fn requested_fault_exits_with_the_pinned_code() {
        const CHILD_ENV: &str = "TES3_DL_FAULT_TEST_CHILD";
        if std::env::var_os(CHILD_ENV).is_some() {
            exit_if_requested("after_state_invalidation");
            panic!("configured fault did not exit");
        }

        let status = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "storage::fault::tests::requested_fault_exits_with_the_pinned_code"])
            .env(CHILD_ENV, "1")
            .env(FAULT_EXIT_ENV, "after_state_invalidation")
            .status()
            .unwrap();
        assert_eq!(status.code(), Some(FAULT_EXIT_CODE));
    }
}
