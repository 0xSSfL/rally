//! parse_ssh_config and machines_from_blocks tests.

use rally::ssh_config::{machines_from_blocks, parse_ssh_config};

#[test]
fn parses_ssh_config_blocks() {
    let text = r#"
        # a comment line
        Host scrap
            HostName 78.46.137.177
            Port 7264
            User sahg

        Host scraping scraping-admin
            HostName 5.75.147.151
            Port 7264

        Host zsync
            HostName 78.46.137.177
            Port 7264
            User zsync
    "#;
    let blocks = parse_ssh_config(text);
    assert_eq!(blocks.len(), 3);
    assert_eq!(blocks[0].hosts, vec!["scrap"]);
    assert_eq!(blocks[0].hostname, "78.46.137.177");
    assert_eq!(blocks[0].port, 7264);
    assert_eq!(blocks[0].user.as_deref(), Some("sahg"));
    assert_eq!(blocks[1].hosts, vec!["scraping", "scraping-admin"]);
    assert_eq!(blocks[1].hostname, "5.75.147.151");
    assert_eq!(blocks[2].user.as_deref(), Some("zsync"));
}

#[test]
fn machines_from_blocks_makes_ssh_machines() {
    let text = "Host scrap\n  HostName 78.46.137.177\n  Port 7264\n  User sahg\nHost zsync\n  HostName 78.46.137.177\n  Port 7264\n  User zsync\n";
    let machines = machines_from_blocks(parse_ssh_config(text));
    let scrap = machines.iter().find(|m| m.id == "scrap").unwrap();
    assert_eq!(scrap.name, "scrap");
    let ssh = scrap.ssh.as_ref().unwrap();
    assert_eq!(ssh.host, "78.46.137.177");
    assert_eq!(ssh.port, 7264);
    assert_eq!(ssh.user.as_deref(), Some("sahg"));
    assert!(machines.iter().any(|m| m.id == "zsync"));
}

#[test]
fn machines_from_blocks_skips_wildcards() {
    let text = "Host *\n  HostName anything\nHost foo\n  HostName bar\n";
    let machines = machines_from_blocks(parse_ssh_config(text));
    assert_eq!(machines.len(), 1);
    assert_eq!(machines[0].id, "foo");
}

#[test]
fn empty_config_yields_no_machines() {
    assert!(machines_from_blocks(parse_ssh_config("")).is_empty());
    assert!(parse_ssh_config("# only comments\n\n  # indented comment\n").is_empty());
}
