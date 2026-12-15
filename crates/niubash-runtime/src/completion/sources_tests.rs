mod tests {
    use super::super::*;

    fn names(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| value.to_string()).collect()
    }

    #[test]
    fn passwd_parser_reads_only_the_login_field() {
        let contents = "\
# local accounts
root:x:0:0:root:/root:/bin/bash

alice:$6$rounds=1000$hash:1000:1000:Alice:/home/alice:/bin/sh
nobody:*:65534:65534::/:/usr/sbin/nologin
malformed-line-without-colons
";
        assert_eq!(
            passwd_usernames(contents),
            names(&["root", "alice", "nobody"]),
            "the password and later fields never leak into a username"
        );
    }

    #[test]
    fn username_matching_preserves_the_tilde_and_filters_by_prefix() {
        let users = names(&["root", "alice", "bob"]);
        assert_eq!(
            username_matches(&users, "~a").unwrap().completions,
            names(&["~alice"])
        );
        // GNU also completes a bare name when the word has no `~`.
        assert_eq!(
            username_matches(&users, "b").unwrap().completions,
            names(&["bob"])
        );
        assert_eq!(
            username_matches(&users, "~").unwrap().completions,
            names(&["~alice", "~bob", "~root"])
        );
        assert!(username_matches(&users, "~zzz").is_none());
    }

    #[test]
    fn hosts_parser_skips_addresses_comments_and_blanks() {
        let contents = "\
# /etc/hosts
127.0.0.1 localhost localhost.localdomain
   10.0.0.5 buildbox builder   # inline comment
$include /etc/hosts.local
";
        assert_eq!(
            hosts_file_hostnames(contents),
            names(&["localhost", "localhost.localdomain", "buildbox", "builder"]),
            "only the names after the address are candidates"
        );
    }

    #[test]
    fn hostname_matching_preserves_the_at_marker_and_filters_by_prefix() {
        let hosts = names(&["localhost", "buildbox", "builder"]);
        assert_eq!(
            hostname_matches(&hosts, "@bu").unwrap().completions,
            names(&["@buildbox", "@builder"])
        );
        assert_eq!(
            hostname_matches(&hosts, "loc").unwrap().completions,
            names(&["localhost"])
        );
        assert_eq!(
            hostname_matches(&hosts, "@").unwrap().completions,
            names(&["@buildbox", "@builder", "@localhost"])
        );
        assert!(hostname_matches(&hosts, "@gone").is_none());
    }
}
