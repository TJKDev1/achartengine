//! Checks the "your first plugin" guide: its code is this crate's and the plugin's, and the
//! program prints what the guide says it prints.

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    const GUIDE: &str = include_str!("../../../../docs/guide/first-plugin.md");

    #[test]
    fn the_program_prints_the_plugins_averages() {
        let wasm = achart_host_wasmtime::build_plugin!("achart-example-sma").unwrap();
        let path = Path::new(env!("CARGO_TARGET_TMPDIR")).join("achart_example_sma.wasm");
        fs::write(&path, wasm).unwrap();
        let output = Command::new(env!("CARGO_BIN_EXE_achart-example-run"))
            .arg(&path)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "the program failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let printed = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            printed, "example.sma asks for []\n3 11\n4 missing\n5 missing\n6 missing\n7 14\n8 15\n",
            "the averages of 10, 11, 12, missing, 13, 14, 15, 16 over 3 bars"
        );
        assert!(
            GUIDE.contains(&format!("```text\n{printed}```\n")),
            "the guide shows the program's output"
        );
    }

    #[test]
    fn the_guide_shows_the_code_as_it_is() {
        let files = [
            ("sma/src/lib.rs", include_str!("../../sma/src/lib.rs")),
            ("run/src/main.rs", include_str!("../src/main.rs")),
        ];
        for (file, code) in files {
            // The guide leaves out the plugin's own tests, which a reader doesn't need.
            let code = code.replace("\n#[cfg(test)]\nmod tests;\n", "");
            assert!(
                GUIDE.contains(&format!("```rust\n{code}```\n")),
                "the guide's copy of {file} differs from examples/first-plugin/{file}"
            );
        }
    }
}
