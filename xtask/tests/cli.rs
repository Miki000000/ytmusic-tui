//! Runs the built `xtask` binary, since exit codes are the contract `cargo xtask` offers CI.

#[cfg(test)]
mod tests {
    use std::process::{Command, Output};

    fn xtask(args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_xtask"))
            .args(args)
            .output()
            .expect("xtask binary runs")
    }

    #[test]
    fn measure_rejects_an_unknown_rule_and_lists_the_valid_ones() {
        let output = xtask(&["measure", "no-such-rule"]);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            output.status.code(),
            Some(2),
            "unknown rule exits 2: {stderr}"
        );
        assert!(
            stderr.contains("magic-number"),
            "lists valid rules: {stderr}"
        );
    }

    #[test]
    fn measure_accepts_a_known_rule() {
        let output = xtask(&["measure", "magic-number"]);
        assert_eq!(output.status.code(), Some(0), "known rule exits 0");
    }

    #[test]
    fn measure_without_a_rule_exits_2() {
        assert_eq!(
            xtask(&["measure"]).status.code(),
            Some(2),
            "rule is required"
        );
    }
}
