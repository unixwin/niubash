mod tests {
    use super::super::format_line;

    #[test]
    fn trace_line_keeps_the_parsed_shape() {
        // The first line has no previous stage; later lines carry the
        // process-wide delta in milliseconds.
        assert_eq!(
            format_line(0, None, "main: entry"),
            "NIU_TRACE_STARTUP:      0.0 ms  (delta        -)  main: entry\n"
        );
        assert_eq!(
            format_line(8_726, Some(8_726), "winuxcmd selected"),
            "NIU_TRACE_STARTUP:      8.7 ms  (delta    8.726)  winuxcmd selected\n"
        );
        // scripts/perf/ttp-bench.py splits on the marker, then on `ms`, and
        // keys the stage by everything after the closing parenthesis.
        let line = format_line(12_345, Some(57), "Shell::new done");
        let after = line.split("NIU_TRACE_STARTUP:").nth(1).unwrap().trim();
        let (cumulative, rest) = after.split_once(" ms").unwrap();
        assert_eq!(cumulative.trim(), "12.3");
        assert_eq!(rest.split_once(')').unwrap().1.trim(), "Shell::new done");
    }
}
