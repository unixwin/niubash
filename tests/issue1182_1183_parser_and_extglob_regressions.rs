//! End-to-end `niu` CI regression pins for niubash#1182 and niubash#1183.
//!
//! - niubash#1182 (engine fix: rubash#4401): defining functions with non-POSIX
//!   names (`/`, `:`, `.`, `-`) via the `function NAME { ... }` form inside a
//!   `{ ... }` brace group must parse and execute cleanly under both `niu -n`
//!   and `. script` sourcing.
//! - niubash#1183 (engine fix: rubash#4402): completion/plugin functions using
//!   extglob patterns (`?(...)`, `*(...)`, `@(...)`, `!(...)`) defined under
//!   `shopt -s extglob` must survive process-substitution and pipeline respawns
//!   without `error importing function definition` diagnostics on stderr.

use std::fs;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

fn niu_binary() -> PathBuf {
    PathBuf::from(env!("CARGO_BIN_EXE_niu"))
}

fn run_niu(args: &[&str]) -> (String, String, Option<i32>) {
    let output = Command::new(niu_binary())
        .args(args)
        .env_remove("BASH_ENV")
        .stdin(Stdio::null())
        .output()
        .expect("spawn niu");
    (
        String::from_utf8_lossy(&output.stdout).replace("\r\n", "\n"),
        String::from_utf8_lossy(&output.stderr).replace("\r\n", "\n"),
        output.status.code(),
    )
}

fn write_unique_script(tag: &str, body: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join("niubash-1182-1183");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{tag}-{}-{seq}.sh", std::process::id()));
    fs::write(&path, format!("{body}\n")).unwrap();
    path
}

#[test]
fn issue1182_brace_group_non_posix_function_names_source_and_run() {
    let script = write_unique_script(
        "issue1182",
        "{\n\
         function a/b {\n\
             echo slash\n\
         }\n\
         function a:b {\n\
             echo colon\n\
         }\n\
         function a.b {\n\
             echo dot\n\
         }\n\
         function a-b {\n\
             echo dash\n\
         }\n\
         }",
    );
    let script_str = script.to_string_lossy().replace('\\', "/");

    let (check_out, check_err, check_code) = run_niu(&["-n", &script_str]);
    assert_eq!(check_code, Some(0), "niu -n stderr: {check_err}");
    assert_eq!(check_out, "");
    assert_eq!(check_err, "");

    let cmd = format!(". '{script_str}'; a/b; a:b; a.b; a-b");
    let (stdout, stderr, code) = run_niu(&["-c", &cmd]);
    let _ = fs::remove_file(&script);

    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert_eq!(stderr, "");
    assert_eq!(stdout, "slash\ncolon\ndot\ndash\n");
}

#[test]
fn issue1183_extglob_completion_functions_survive_procsub_and_pipeline_respawn() {
    let script = r#"
shopt -s extglob

_comp_abspath() {
    case $1 in
        /..?(/*)) echo abs-hit ;;
        *) echo abs-miss ;;
    esac
}

_comp_compgen_usage() {
    case $1 in
        -?(\[)+([a-zA-Z0-9?])) echo usage-hit ;;
        *) echo usage-miss ;;
    esac
}

_comp_cmd_omb() {
    case $1 in
        plugin::@(disable|enable|load)) echo omb-hit ;;
        *) echo omb-miss ;;
    esac
}

_comp_complete_longopt() {
    case $1 in
        --!(no-*)dir*) echo opt-hit ;;
        *) echo opt-miss ;;
    esac
}

IFS= read -r p1 < <(_comp_abspath /../foo)
IFS= read -r p2 < <(_comp_compgen_usage -a1)
IFS= read -r p3 < <(_comp_cmd_omb plugin::load)
IFS= read -r p4 < <(_comp_complete_longopt --outdir)
printf '%s %s %s %s\n' "$p1" "$p2" "$p3" "$p4"

export -f _comp_cmd_omb
_comp_cmd_omb plugin::enable | while IFS= read -r line; do
    printf 'pipe:%s\n' "$line"
done
"#;

    let (stdout, stderr, code) = run_niu(&["-c", script]);
    assert_eq!(code, Some(0), "stderr: {stderr}");
    assert!(
        !stderr.contains("error importing function definition"),
        "unexpected import failure on stderr: {stderr}"
    );
    assert!(
        !stderr.contains("syntax error"),
        "unexpected syntax error on stderr: {stderr}"
    );
    assert_eq!(stdout, "abs-hit usage-hit omb-hit opt-hit\npipe:omb-hit\n");
}
