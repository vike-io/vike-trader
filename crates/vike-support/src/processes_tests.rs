use super::*;

/// The file always opens with the moment it shows, whatever the platform.
#[test]
fn the_first_line_names_the_moment_of_collection() {
    let text = processes_text("2026-11-25T19:00:00.000Z");
    let first = text.lines().next().unwrap_or_default();
    assert!(first.contains("2026-11-25T19:00:00.000Z"), "{first}");
    assert!(first.contains("not of the incident"), "{first}");
    #[cfg(not(target_os = "linux"))]
    assert!(text.contains("not collected"), "{text}");
}

#[cfg(target_os = "linux")]
mod linux_proc {
    use super::linux::{WITHHELD, address, list, parent_of, socket_line, vike_argv};

    /// The parent is read after the command's LAST `)`, so a command holding spaces and parentheses
    /// does not shift the fields.
    #[test]
    fn the_parent_is_read_past_a_command_with_spaces_and_parentheses() {
        assert_eq!(parent_of("1234 (vike-backend) S 1 1234 1234 0 -1"), Some(1));
        assert_eq!(parent_of("77 (a (b) c) R 42 77 77 0 -1"), Some(42));
        assert_eq!(parent_of("garbage"), None);
    }

    /// The kernel's hex rows decode to the addresses `ss` prints (a little-endian machine's rows).
    #[cfg(target_endian = "little")]
    #[test]
    fn a_tcp_row_decodes_to_its_addresses_and_state() {
        assert_eq!(
            address("0100007F:1F90").map(|a| a.to_string()).as_deref(),
            Some("127.0.0.1:8080")
        );
        assert_eq!(
            address("00000000000000000000000001000000:1B59").map(|a| a.to_string()).as_deref(),
            Some("[::1]:7001")
        );
        let listen = "   0: 00000000:1B59 00000000:0000 0A 00000000:00000000 00:00000000 00000000  1000        0 4242 1 0000000000000000 100 0 0 10 0";
        assert_eq!(socket_line(listen), Some((4242, "tcp LISTEN 0.0.0.0:7001".to_string())));
        let open = "   1: 0100007F:9C40 0100007F:1B59 01 00000000:00000000 00:00000000 00000000  1000        0 99 1 0000000000000000 20 4 30 10 -1";
        assert_eq!(
            socket_line(open),
            Some((99, "tcp ESTABLISHED 127.0.0.1:40000 -> 127.0.0.1:7001".to_string()))
        );
        assert_eq!(socket_line("  sl  local_address rem_address   st tx_queue"), None);
    }

    /// The real `/proc`: told that THIS test binary is vike's, the listing finds this process and the
    /// port it listens on; told that nothing is, it lists nothing.
    #[test]
    fn the_real_proc_lists_this_process_and_its_listening_port() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind a loopback port");
        let port = listener.local_addr().expect("its address").port();
        let own_exe = std::env::current_exe().expect("the test's exe");
        let own_name = own_exe.file_name().and_then(|n| n.to_str()).expect("a name").to_string();

        let text = list(std::path::Path::new("/proc"), |exe| exe == own_name).expect("/proc lists");
        assert!(text.contains(&format!("pid {} ", std::process::id())), "{text}");
        assert!(text.contains(&format!("tcp LISTEN 127.0.0.1:{port}")), "{text}");

        let none = list(std::path::Path::new("/proc"), |_| false).expect("/proc lists");
        assert!(none.ends_with("no vike process this user can read is running\n"), "{none}");
        drop(listener);
    }

    /// A process whose executable is private to another user (pid 1, root's, when this test is not
    /// root) is COUNTED in a line of its own, never skipped without a word.
    #[test]
    fn processes_of_other_users_are_counted_not_silently_skipped() {
        let private = std::fs::read_link("/proc/1/exe")
            .is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied);
        let text = list(std::path::Path::new("/proc"), |_| false).expect("/proc lists");
        let line = text.lines().find(|l| l.starts_with("could not read "));
        if !private {
            eprintln!(
                "SKIPPED the count's check: this test runs as a user who can read pid 1 (root?)"
            );
            return;
        }
        let line = line.unwrap_or_else(|| panic!("the private processes are counted:\n{text}"));
        let count: usize = line["could not read ".len()..]
            .split(' ')
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or_else(|| panic!("a count: {line}"));
        assert!(count >= 1 && line.contains("named vike-*"), "{line}");
    }

    /// A vike program's command line is masked as `vike-trader`'s log masks its own: a secret-named
    /// flag's value, inline or as the next token, and a credential verb's whole tail.
    #[test]
    fn a_vike_command_line_is_masked_by_name_and_by_credential_verb() {
        let argv = |words: &[&str]| words.iter().map(|w| (*w).to_string()).collect::<Vec<_>>();
        assert_eq!(
            vike_argv(&argv(&[
                "vike-backend",
                "tradehub",
                "--api-key",
                "abc123",
                "--token=xyz",
                "--port",
                "7001"
            ])),
            "vike-backend tradehub --api-key <redacted> --token=<redacted> --port 7001"
        );
        assert_eq!(
            vike_argv(&argv(&[
                "vike-trader",
                "secrets",
                "ibc-start",
                "--user=bob",
                "--pw=Hunter2",
                "U1234567"
            ])),
            "vike-trader secrets ibc-start <redacted> <redacted> <redacted>"
        );
    }

    /// THE leak this rule closes: a non-vike process below a vike one (IBC's `ibcstart.sh … --pw=…`,
    /// the gateway's java with its bare login words) is listed by its executable alone; its arguments
    /// never reach the file.
    #[test]
    fn a_child_that_is_not_a_vike_program_shows_no_arguments() {
        use std::process::Stdio;
        // Null stdio and a short sleep: the orphaned `sleep` holds no handle of the test's and ends soon.
        let mut child = std::process::Command::new("sh")
            .args(["-c", "sleep 5; true", "ibcstart.sh", "--pw=PLANTEDPASSWORD", "PLANTEDLOGIN"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn a shell child");
        let own_exe = std::env::current_exe().expect("the test's exe");
        let own_name = own_exe.file_name().and_then(|n| n.to_str()).expect("a name").to_string();

        let text = list(std::path::Path::new("/proc"), |exe| exe == own_name).expect("/proc lists");
        let _ = child.kill();
        let _ = child.wait();
        let line = text
            .lines()
            .find(|l| l.starts_with(&format!("pid {} ", child.id())))
            .unwrap_or_else(|| panic!("the child is listed:\n{text}"));
        assert!(line.ends_with(WITHHELD), "{line}");
        assert!(!text.contains("PLANTED"), "a child's arguments reached the listing:\n{text}");
    }
}
