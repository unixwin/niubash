mod tests {
    use super::super::*;
    use std::sync::atomic::AtomicUsize;

    fn request(source: &str, name: &str) -> ThemePreviewRequest {
        ThemePreviewRequest {
            source_id: source.to_string(),
            name: name.to_string(),
        }
    }

    #[test]
    fn marker_extraction_ignores_load_noise_and_keeps_exact_bytes() {
        let noisy =
            b"loading robbyrussell\n__NIU_PS1_BEGIN__\n\x1b[32mface \x1b[0m$ \n__NIU_PS1_END__\n";
        let extracted = extract_rendered_ps1(noisy).expect("markers found");
        assert_eq!(extracted, "\x1b[32mface \x1b[0m$ ");
        assert!(extract_rendered_ps1(b"no markers here").is_none());
        assert!(extract_rendered_ps1(b"__NIU_PS1_BEGIN__\n").is_none());
    }

    #[test]
    fn preview_lines_strip_ignore_markers_keep_colors_and_cap() {
        // \x01/\x02 are the readline ignore markers the engine emits with
        // line editing on; literal \[ \] are the PS1 spelling of the same.
        let lines = preview_lines("\x01\x1b[32m\x02user\x01\x02@host\n$ ");
        assert_eq!(lines, vec!["\x1b[32muser@host", "$ "]);

        let escaped = preview_lines("\\[\\e[35m\\]x ");
        assert_eq!(escaped, vec!["\\e[35mx ".to_string()]);

        let tall = preview_lines("1\n2\n3\n4\n5\n6\n");
        assert_eq!(tall.len(), MAX_PREVIEW_LINES);
        assert!(tall[3].ends_with('…'), "{tall:?}");
    }

    #[test]
    fn cache_starts_lazy_and_caches_after_first_render() {
        let renders = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&renders);
        let cache = GalleryPreviews::with_renderer(Arc::new(move |_request| {
            counter.fetch_add(1, Ordering::SeqCst);
            std::thread::sleep(Duration::from_millis(40));
            PreviewOutcome::Rendered(vec!["face $ ".to_string()])
        }));
        // First ask: within the grace window the render (40ms) lands, so the
        // caller sees the ready lines — one render started, lazily.
        let lines = cache.lines_for("oh-my-bash", "robbyrussell", Duration::from_secs(2));
        assert_eq!(lines, vec!["face $ "]);
        // Second ask: served from the cache, the renderer must not run again.
        let again = cache.lines_for("oh-my-bash", "robbyrussell", Duration::from_secs(2));
        assert_eq!(again, vec!["face $ "]);
        assert_eq!(renders.load(Ordering::SeqCst), 1);
        // A different theme is its own cache entry.
        let _ = cache.lines_for("oh-my-bash", "agnoster", Duration::from_secs(2));
        assert_eq!(renders.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn cache_shows_placeholder_within_bounded_grace_when_render_is_slow() {
        let cache = GalleryPreviews::with_renderer(Arc::new(|_request| {
            std::thread::sleep(Duration::from_millis(250));
            PreviewOutcome::Rendered(vec!["slow face".to_string()])
        }));
        let started = Instant::now();
        let lines = cache.lines_for("s", "slow", Duration::from_millis(30));
        let elapsed = started.elapsed();
        assert_eq!(lines, vec![RENDERING_PLACEHOLDER]);
        assert!(
            elapsed < Duration::from_millis(200),
            "the grace bound must hold, took {elapsed:?}"
        );
        // The render still lands afterwards.
        std::thread::sleep(Duration::from_millis(400));
        let lines = cache.lines_for("s", "slow", Duration::from_millis(0));
        assert_eq!(lines, vec!["slow face"]);
    }

    #[test]
    fn failure_degrades_to_the_one_line_note() {
        let cache = GalleryPreviews::with_renderer(Arc::new(|request| {
            if request.name == "broken" {
                PreviewOutcome::Unavailable("boom".to_string())
            } else {
                PreviewOutcome::Rendered(vec!["ok".to_string()])
            }
        }));
        let lines = cache.lines_for("s", "broken", Duration::from_secs(2));
        assert_eq!(lines, vec!["(preview unavailable: boom)"]);
        // The failure is cached: same one line, no re-render loop.
        let again = cache.lines_for("s", "broken", Duration::from_secs(2));
        assert_eq!(again, vec!["(preview unavailable: boom)"]);
    }

    #[test]
    fn keys_of_different_sources_do_not_collide() {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let seen2 = Arc::clone(&seen);
        let cache = GalleryPreviews::with_renderer(Arc::new(move |request| {
            seen2.lock().unwrap().push(request.clone());
            PreviewOutcome::Rendered(vec![request.name.clone()])
        }));
        let a = cache.lines_for("oh-my-bash", "demox", Duration::from_secs(2));
        let b = cache.lines_for("bash-it", "demox", Duration::from_secs(2));
        assert_eq!(a, vec!["demox"]);
        assert_eq!(b, vec!["demox"]);
        assert_eq!(seen.lock().unwrap().len(), 2, "both renders must run");
        assert_eq!(
            seen.lock().unwrap()[0].source_id,
            "oh-my-bash",
            "same-name themes from different sources render separately"
        );
    }

    #[test]
    fn measure_placeholder_is_constant_and_render_free() {
        let renders = Arc::new(AtomicUsize::new(0));
        let counter = Arc::clone(&renders);
        let cache = GalleryPreviews::with_renderer(Arc::new(move |_request| {
            counter.fetch_add(1, Ordering::SeqCst);
            PreviewOutcome::Rendered(vec!["x".to_string()])
        }));
        let height = GalleryPreviews::measure_placeholder().len();
        assert_eq!(
            GalleryPreviews::measure_placeholder().len(),
            height,
            "the pane height must be constant"
        );
        assert_eq!(renders.load(Ordering::SeqCst), 0, "no renders started");
        let _ = cache; // workers stay idle through the whole measure phase
    }

    #[test]
    fn request_identity_round_trips() {
        let req = request("oh-my-bash", "robbyrussell");
        assert_eq!(req, request("oh-my-bash", "robbyrussell"));
        assert_ne!(req, request("oh-my-bash", "agnoster"));
    }
}
