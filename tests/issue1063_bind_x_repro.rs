#[path = "interactive/driver.rs"]
mod driver;

use driver::{require_pty_or_skip, NiuSession, DEFAULT_TIMEOUT};

#[test]
fn repro_bind_x_chord_and_alt_and_readline_vars() {
    if !require_pty_or_skip("repro_bind_x_chord_and_alt_and_readline_vars") {
        return;
    }
    let rc = format!(
        "{}\n\
         _zinsert() {{\n\
             echo \"GOT_LINE=[$READLINE_LINE] GOT_POINT=[$READLINE_POINT]\"\n\
             READLINE_LINE=\"echo $READLINE_LINE\"\n\
             READLINE_POINT=5\n\
         }}\n\
         bind -x '\"\\es\": _zinsert'\n",
        driver::default_rc()
    );
    let mut session = NiuSession::spawn_custom("issue1063", &rc, &[], (100, 30), DEFAULT_TIMEOUT);
    session.wait_ready();

    // 1. Register bind -x interactively at the prompt, then trigger \C-x\C-t
    session.send_line(r#"bind -x '"\C-x\C-t":echo OK'"#);
    session.expect_prompt();
    session.send("\u{18}\u{14}");
    session.expect("OK");
    session.expect_prompt();

    // 2. Register inline bind -x reading READLINE_LINE and READLINE_POINT
    session.send_line(r#"bind -x '"\C-x\C-l":echo "L=[$READLINE_LINE] P=[$READLINE_POINT]"'"#);
    session.expect_prompt();
    session.send("hello");
    session.send("\u{18}\u{0c}");
    session.expect("L=[hello] P=[5]");
    session.expect_prompt();
    session.send("\u{15}"); // Ctrl-U clear line

    // 3. Test \es with pre-typed text "world" and cursor movement
    session.send("world");
    session.send("\u{1b}s");
    session.expect("GOT_LINE=[world] GOT_POINT=[5]");
    session.expect_prompt();

    // Verify READLINE_LINE was restored into edit buffer ("echo world")
    session.send_line("");
    session.expect("world");
    session.expect_prompt();

    session.send_line("exit");
    assert_eq!(session.wait_exit(), 0, "{}", session.transcript());
}

/// A history widget can choose whether to run the selected line by
/// rebinding the second chord of its own macro (niubash#1362).
#[test]
fn bind_x_rebinds_remaining_macro_chord_without_losing_the_line() {
    if !require_pty_or_skip("bind_x_rebinds_remaining_macro_chord_without_losing_the_line") {
        return;
    }
    let mut rc = driver::default_rc();
    rc.push_str(
        r#"
pick_line() {
    READLINE_LINE='echo accepted_$((1300+62))'
    READLINE_POINT=${#READLINE_LINE}
    if [[ $did_pick ]]; then
        bind -m emacs '"\C-x\C-_A0\a": ""'
    else
        did_pick=yes
        bind -m emacs '"\C-x\C-_A0\a": accept-line'
    fi
}
bind -m emacs '"\C-x\C-_A0\a": ""'
bind -m emacs '"\C-r": "\C-x\C-_A1\a\C-x\C-_A0\a"'
bind -m emacs -x '"\C-x\C-_A1\a": pick_line'
"#,
    );
    let mut session = NiuSession::spawn_custom("issue1362", &rc, &[], (100, 30), DEFAULT_TIMEOUT);
    session.wait_ready();
    session.send("\u{12}");
    session.expect("accepted_1362");
    session.expect_prompt();

    // Rebinding in the reverse direction must leave an editable line.
    session.send("\u{12}");
    session.expect("accepted_");
    session.expect_absent("accepted_1362", std::time::Duration::from_millis(300));
    session.send_line("_edited");
    session.expect("accepted_1362_edited");
    session.expect_prompt();
    session.send_line("exit");
    assert_eq!(session.wait_exit(), 0, "{}", session.transcript());
}

fn spawn_macro_accept(label: &str) -> NiuSession {
    let mut rc = driver::default_rc();
    rc.push_str(
        r#"
bind -m emacs '"\C-x\C-_A0\a": accept-line'
bind -m emacs '"\C-r": "\C-x\C-_A1\a\C-x\C-_A0\a"'
bind -m emacs -x '"\C-x\C-_A1\a": :'
"#,
    );
    let mut session = NiuSession::spawn_custom(label, &rc, &[], (100, 30), DEFAULT_TIMEOUT);
    session.wait_ready();
    session
}

#[test]
fn bind_x_macro_accept_keeps_incomplete_input_editable() {
    if !require_pty_or_skip("bind_x_macro_accept_keeps_incomplete_input_editable") {
        return;
    }
    let mut session = spawn_macro_accept("macro-continue");
    session.send("echo \"unfinished_$((680+682))");
    session.send("\u{12}");
    session.expect_continuation();
    session.send_line("done\"");
    session.expect("unfinished_1362");
    session.expect_prompt();
    session.send_line("exit");
    assert_eq!(session.wait_exit(), 0, "{}", session.transcript());
}

#[test]
fn bind_x_macro_accept_records_the_command_for_recall() {
    if !require_pty_or_skip("bind_x_macro_accept_records_the_command_for_recall") {
        return;
    }
    let mut session = spawn_macro_accept("macro-history");
    session.send("echo recalled_$((680+682))");
    session.send("\u{12}");
    session.expect("recalled_1362");
    session.expect_prompt();
    session.send("\u{1b}[A");
    session.send_line("_again");
    session.expect("recalled_1362_again");
    session.expect_prompt();
    session.send_line("exit");
    assert_eq!(session.wait_exit(), 0, "{}", session.transcript());
}
