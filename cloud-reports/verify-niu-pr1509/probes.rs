// Standalone client of the runtime's public functions, linked to Cargo's artifacts.
use niubash_runtime::readline_live as live;
use ruline::{EditCommand, Reedline};

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|x| format!("{x:02x}")).collect()
}

fn start(seed: &str) -> Reedline {
    let mut ed = Reedline::create();
    if !seed.is_empty() {
        ed.run_edit_commands(&[EditCommand::InsertString(seed.into())]);
    }
    live::begin_read(&mut ed, "> ");
    ed
}

fn editor(ed: &Reedline) -> String {
    format!(
        "{}@{}",
        hex(ed.current_buffer_contents().as_bytes()),
        ed.current_insertion_point()
    )
}

fn abi() -> String {
    let s = live::snapshot_abi_line();
    format!(
        "{}@{}/{}/{}",
        hex(s.text.as_bytes()),
        s.point,
        s.end,
        s.mark
    )
}

fn keys(id: &str, seed: &str, input: &[u8], expect: &str, pos: usize) {
    let mut ed = start(seed);
    let mut trace = Vec::new();
    let mut accepted = None;
    for &byte in input {
        assert!(accepted.is_none());
        accepted = live::apply_pending_key(&mut ed, byte.into());
        trace.push(editor(&ed));
    }
    let accept = accepted
        .as_deref()
        .map(|s| hex(s.as_bytes()))
        .unwrap_or_else(|| "-".into());
    println!(
        "{id}\tseed={} keys={}\t{} abi={} accept={}",
        hex(seed.as_bytes()),
        hex(input),
        trace.join(","),
        abi(),
        accept
    );
    assert_eq!(ed.current_buffer_contents(), expect, "{id}");
    assert_eq!(ed.current_insertion_point(), pos, "{id}");
    let snap = live::snapshot_abi_line();
    assert_eq!(
        (snap.text.as_str(), snap.point, snap.end),
        (expect, pos, expect.len())
    );
    if matches!(input.last(), Some(b'\r' | b'\n')) {
        assert_eq!(accepted.as_deref(), Some(expect));
        live::finish_accepted(expect, None);
    } else {
        assert!(accepted.is_none());
        live::finish_abandoned();
    }
}

fn boundaries() {
    // Only inspect READCMD, DISPATCHING and DONE. Other bits belong to the ABI.
    let flags = || unsafe { readline::rl_readline_state & 0x0200_0028 };
    let mut ed = start("abc");
    let before = flags();
    live::dispatch_state_begin();
    let during = flags();
    live::dispatch_state_end();
    let after = flags();
    println!("dispatch\tbegin/end\t{before:x},{during:x},{after:x}");
    assert_eq!((before, during, after), (8, 0x28, 8));

    live::apply_pending_key(&mut ed, 0xc3);
    live::apply_pending_key(&mut ed, 0x1b);
    unsafe {
        readline::rl_pending_input = 0x5a;
    }
    live::finish_accepted("abc", Some(2));
    let done = live::take_done();
    let pending = live::take_pending_input();
    println!(
        "accepted\t616263 mark=2 queued=5a\t{} flags={:x} done={done} pending={pending:?}",
        abi(),
        flags()
    );
    assert_eq!(
        (abi().as_str(), flags(), done, pending),
        ("616263@3/3/2", 0x0200_0000, true, None)
    );
    let mut fresh = start("");
    live::apply_pending_key(&mut fresh, b'f'.into());
    println!(
        "reset\tc31b before finish,66 on fresh\t{} abi={}",
        editor(&fresh),
        abi()
    );
    assert_eq!(editor(&fresh), "66@1");
    live::finish_abandoned();
    let done = live::take_done();
    println!("abandoned\t66\t{} flags={:x} done={done}", abi(), flags());
    assert_eq!(
        (abi().as_str(), flags(), done),
        ("@0/0/0", 0x0200_0000, true)
    );
}

// Functions in the unchanged parts of readline_live and its nested keymap.
fn neighbors() {
    let mut ed = start("");
    live::sync_editor_to_abi("aéz", 2, Some(99));
    println!("clamp\t61c3a97a point=2 mark=99\t{}", abi());
    assert_eq!(abi(), "61c3a97a@1/4/4");
    let first = live::sync_abi_to_editor(&mut ed);
    let second = live::sync_abi_to_editor(&mut ed);
    println!(
        "adopt\tsync twice\t{} changed={first},{second}",
        editor(&ed)
    );
    assert_eq!(
        (editor(&ed).as_str(), first, second),
        ("61c3a97a@1", true, false)
    );
    let before = live::snapshot_abi_line();
    live::sync_editor_to_abi("aéz", 1, Some(0));
    let changed = live::abi_line_changed(&before);
    println!("snapshot\tonly mark 4->0\t{} changed={changed}", abi());
    assert!(changed);

    // All ABI accesses in this process are single-threaded.
    unsafe {
        readline::rl_pending_input = 0x5a;
        readline::rl_done = 1;
    }
    let q = (live::take_pending_input(), live::take_pending_input());
    let d = (live::take_done(), live::take_done());
    println!("oneshot\tqueued=5a done=1\t{q:?} {d:?}");
    assert_eq!((q, d), ((Some(90), None), (true, false)));
    live::finish_abandoned();

    let parse = |s| live::parse_payload(&format!("__niu_readline_abi {s}"));
    let (root, bytes) = parse("2 001bfe").unwrap();
    let name = live::root_keymap_for_registry(root);
    let bad = (parse("2 1"), parse("2 zz"), parse("2 00 extra"));
    println!(
        "keymap\t2 001bfe,2 1,2 zz,2 00 extra\t{name} {} {bad:?}",
        hex(&bytes)
    );
    assert_eq!(
        (root, name, hex(&bytes).as_str()),
        (2, "vi-movement", "001bfe")
    );
    assert_eq!(bad, (None, None, None));
}

// Differential coverage of every byte, from a cursor with text on both
// sides. Follow with '!' to expose a held UTF-8 tail or a re-armed ESC.
fn sweep() {
    println!("prefix\tkey\teditor\tabi\taccepted\tappended_editor\tappended_abi");
    for prefix in [false, true] {
        for key in 0..=255 {
            let mut ed = start("one two");
            live::apply_pending_key(&mut ed, 1);
            for _ in 0..4 {
                live::apply_pending_key(&mut ed, 6);
            }
            assert_eq!(ed.current_insertion_point(), 4);
            let label = if prefix {
                live::apply_pending_key(&mut ed, 0x1b);
                "1b"
            } else {
                "-"
            };
            let accepted = live::apply_pending_key(&mut ed, key);
            print!("{label}\t{key:02x}\t{}\t{}\t", editor(&ed), abi());
            if let Some(line) = accepted {
                println!("{}\t-\t-", hex(line.as_bytes()));
                live::finish_accepted(&line, None);
            } else {
                let next = live::apply_pending_key(&mut ed, b'!'.into());
                assert!(next.is_none());
                println!("-\t{}\t{}", editor(&ed), abi());
                live::finish_abandoned();
            }
        }
    }
}

fn main() {
    unsafe {
        readline::rl_initialize();
    }
    if std::env::args().nth(1).as_deref() == Some("--sweep") {
        return sweep();
    }
    println!("case\tinput\tobservation");
    keys("insert-cr", "ac", b"\x02b\r", "abc", 2);
    keys("delete-lf", "abc", b"\x01\x04\x05\x7f\n", "b", 1);
    keys("utf8", "", "🦀".as_bytes(), "🦀", 4);
    keys("incomplete", "", b"\xe2\x82!", "�!", 4);
    keys("invalid", "", b"\xff", "�", 3);
    keys("meta-kill", "one two", b"\x01\x1bf\x1bd", "one", 3);
    keys("rearm", "one two", b"\x1b\x1bb", "one two", 4);
    keys("unmapped", "", b"\x1b?X", "X", 1);
    keys("meta-high", "", b"\x1b\xc3\xa9", "é", 2);
    boundaries();
    neighbors();
}
