//! Unit tests of compress and extract on the server: the probe answer, the commands, reading
//! the tools' output and how their exit status ends a row, the clean-up paths, and Checking.

use std::sync::Arc;

use super::{
    ArchiveTools, CONNECTION_LOST, Ended, Line, Output, ProbeAnswer, TOOLS_COMMAND, Tool, ToolSet,
    check_compress, command_stopped, compress_command, copy_tools_line, delete_tools_line,
    extract_command, leftover_path, names_input, tools_from, tools_line,
};
use crate::archive::ArchiveKind;
use crate::sftp::fake_fs::FakeFs;

/// Owned names.
///
/// @param list the names.
/// @return the names.
fn names(list: &[&str]) -> Vec<String> {
    list.iter().map(|name| (*name).to_owned()).collect()
}

#[test]
fn the_probe_answer_gives_the_tools_or_no_commands() {
    assert_eq!(
        TOOLS_COMMAND,
        "sh -c 'for t in tar gzip zip unzip cp mv rm find; do command -v \"$t\" >/dev/null 2>&1 \
         && echo \"$t\"; done; rm -rfv -- /dev/null/penssh-probe >/dev/null 2>&1 && echo rm-v; \
         rm -rf --one-file-system -- /dev/null/penssh-probe >/dev/null 2>&1 && echo rm-one-fs; \
         exit 0'"
    );
    assert_eq!(
        tools_from(&ProbeAnswer::Printed(
            b"tar\ngzip\nzip\nunzip\ncp\nmv\nrm\nfind\nrm-v\nrm-one-fs\n".to_vec()
        )),
        ArchiveTools::Found(ToolSet::all())
    );
    // rm and find without the two options (BusyBox, or an rm that knows neither).
    assert_eq!(
        tools_from(&ProbeAnswer::Printed(b"rm\nfind\n".to_vec())),
        ArchiveTools::Found(ToolSet {
            rm: true,
            find: true,
            ..ToolSet::default()
        })
    );
    // rm with -v but not --one-file-system, and no find.
    assert_eq!(
        tools_from(&ProbeAnswer::Printed(b"rm\nrm-v\n".to_vec())),
        ArchiveTools::Found(ToolSet {
            rm: true,
            rm_verbose: true,
            ..ToolSet::default()
        })
    );
    assert_eq!(
        tools_from(&ProbeAnswer::Printed(b"cp\n".to_vec())),
        ArchiveTools::Found(ToolSet {
            cp: true,
            ..ToolSet::default()
        })
    );
    assert_eq!(
        tools_from(&ProbeAnswer::Printed(b"tar\r\ngzip\n".to_vec())),
        ArchiveTools::Found(ToolSet {
            tar: true,
            gzip: true,
            ..ToolSet::default()
        })
    );
    // A refused exec request: the server runs no commands.
    assert_eq!(tools_from(&ProbeAnswer::Refused), ArchiveTools::NoCommands);
    // No answer in time counts as none found.
    assert_eq!(
        tools_from(&ProbeAnswer::Nothing),
        ArchiveTools::Found(ToolSet::default())
    );
    // Lines that are not a tool's name (a login banner) are ignored.
    assert_eq!(
        tools_from(&ProbeAnswer::Printed(b"Welcome!\nunzip\n".to_vec())),
        ArchiveTools::Found(ToolSet {
            unzip: true,
            ..ToolSet::default()
        })
    );
}

#[test]
fn the_probe_log_lines() {
    assert_eq!(
        tools_line(ArchiveTools::Found(ToolSet::all())).as_deref(),
        Some("Archive tools on the server: tar, gzip, zip, unzip")
    );
    assert_eq!(
        tools_line(ArchiveTools::Found(ToolSet {
            tar: true,
            gzip: true,
            ..ToolSet::default()
        }))
        .as_deref(),
        Some("Archive tools on the server: tar, gzip (zip and unzip not found)")
    );
    assert_eq!(
        tools_line(ArchiveTools::Found(ToolSet {
            zip: false,
            ..ToolSet::all()
        }))
        .as_deref(),
        Some("Archive tools on the server: tar, gzip, unzip (zip not found)")
    );
    assert_eq!(
        tools_line(ArchiveTools::Found(ToolSet::default())).as_deref(),
        Some("Archive tools on the server: none (tar, gzip, zip and unzip not found)")
    );
    assert_eq!(
        tools_line(ArchiveTools::NoCommands).as_deref(),
        Some("The server does not run commands: Compress and Extract are off in the remote pane.")
    );
    assert_eq!(tools_line(ArchiveTools::Unknown), None);
    // cp and mv get a line of their own, only when one is missing.
    assert_eq!(copy_tools_line(ArchiveTools::Found(ToolSet::all())), None);
    assert_eq!(
        copy_tools_line(ArchiveTools::Found(ToolSet {
            mv: false,
            ..ToolSet::all()
        }))
        .as_deref(),
        Some("Copy tools on the server: cp (mv not found)")
    );
    assert_eq!(
        copy_tools_line(ArchiveTools::Found(ToolSet::default())).as_deref(),
        Some("Copy tools on the server: none (cp and mv not found)")
    );
    assert_eq!(copy_tools_line(ArchiveTools::NoCommands), None);
    // A delete gets a line only when rm is missing.
    assert_eq!(delete_tools_line(ArchiveTools::Found(ToolSet::all())), None);
    assert_eq!(
        delete_tools_line(ArchiveTools::Found(ToolSet {
            find: false,
            rm_verbose: false,
            rm_one_fs: false,
            ..ToolSet::all()
        })),
        None
    );
    assert_eq!(
        delete_tools_line(ArchiveTools::Found(ToolSet {
            rm: false,
            ..ToolSet::all()
        }))
        .as_deref(),
        Some("Delete on the server uses SFTP (rm was not found).")
    );
    assert_eq!(delete_tools_line(ArchiveTools::NoCommands), None);
    assert_eq!(delete_tools_line(ArchiveTools::Unknown), None);
}

#[test]
fn the_commands_take_their_paths_as_quoted_arguments() {
    assert_eq!(
        compress_command(
            ArchiveKind::TarGz,
            "/srv/Bob's site",
            ".-site.tar.gz.penssh-part"
        ),
        r#"sh -c 'cd -- "$1" && rm -f -- "$2" && echo "penssh-pid $$" && exec env LC_ALL=C tar -czvf "$2" -T -' sh '/srv/Bob'\''s site' '.-site.tar.gz.penssh-part'"#
    );
    assert_eq!(
        compress_command(ArchiveKind::Zip, "/srv/Ảnh", ".Ảnh.zip.penssh-part"),
        r#"sh -c 'cd -- "$1" && rm -f -- "$2" && echo "penssh-pid $$" && exec zip -r -y "$2" -@' sh '/srv/Ảnh' '.Ảnh.zip.penssh-part'"#
    );
    assert_eq!(
        extract_command(ArchiveKind::Tar, "/srv/out", "/srv/it's.tar"),
        r#"sh -c 'mkdir -p -- "$1" && echo "penssh-pid $$" && exec env LC_ALL=C tar -xvokf "$2" -C "$1"' sh '/srv/out' '/srv/it'\''s.tar'"#
    );
    assert_eq!(
        extract_command(ArchiveKind::TarGz, "/srv/-out", "/srv/-x.tgz"),
        r#"sh -c 'mkdir -p -- "$1" && echo "penssh-pid $$" && exec env LC_ALL=C tar -xzvokf "$2" -C "$1"' sh '/srv/-out' '/srv/-x.tgz'"#
    );
    assert_eq!(
        extract_command(ArchiveKind::Zip, "/srv/Ảnh", "/srv/Ảnh.zip"),
        r#"sh -c 'mkdir -p -- "$1" && echo "penssh-pid $$" && exec unzip -n "$2" -d "$1"' sh '/srv/Ảnh' '/srv/Ảnh.zip'"#
    );
    // unzip reads its archive name as a pattern: its wildcards go escaped (tar's do not).
    assert_eq!(
        extract_command(ArchiveKind::Zip, "/srv/out", r"/srv/b[1]*?\.zip"),
        r#"sh -c 'mkdir -p -- "$1" && echo "penssh-pid $$" && exec unzip -n "$2" -d "$1"' sh '/srv/out' '/srv/b\[1]\*\?\\.zip'"#
    );
    assert!(
        extract_command(ArchiveKind::Tar, "/srv/out", "/srv/b*.tar").ends_with("'/srv/b*.tar'")
    );
}

#[test]
fn a_file_tar_refused_before_it_named_it_is_never_left_cut() {
    // Block-buffered -v output: the "File exists" line comes before the name line.
    let mut output = Output::new(Tool::TarExtract);
    output.hear_output(b"penssh-pid 9\nnew.txt\n");
    output.hear_errors(b"tar: old.txt: Cannot open: File exists\n");
    assert_eq!(output.last_new(), Some("new.txt"));
    output.hear_output(b"old.txt\n");
    assert_eq!(
        output.last_new(),
        None,
        "old.txt was the user's file, and new.txt was whole once tar went on"
    );
    assert_eq!(output.kept(), 1);
    assert_eq!(output.files(), 2);
    output.hear_output(b"next.txt\n");
    assert_eq!(output.last_new(), Some("next.txt"));
}

#[test]
fn tar_notices_go_to_the_log_and_never_give_the_reason() {
    // GNU tar 1.35 on a `../escape.txt` member.
    let mut refused = Output::new(Tool::TarExtract);
    refused.hear_errors(
        b"tar: Removing leading `../' from member names\ntar: ../escape.txt: Member name contains '..'\ntar: Exiting with failure status due to previous errors\n",
    );
    assert_eq!(
        refused.notices(),
        ["tar: Removing leading `../' from member names".to_owned()]
    );
    assert_eq!(
        refused.end(Ended::Exited(2)),
        Err("tar: ../escape.txt: Member name contains '..'".to_owned())
    );
    // Only notices and kept files: exit 2 is Done.
    let mut kept = Output::new(Tool::TarExtract);
    kept.hear_errors(
        b"tar: Removing leading '/' from member names\ntar: a: Cannot open: File exists\ntar: Exiting with failure status due to previous errors\n",
    );
    assert_eq!(kept.end(Ended::Exited(2)), Ok(()));
    // A notice and no real error: the exit status gives the reason.
    let mut bare = Output::new(Tool::TarCompress);
    bare.hear_errors(b"tar: Removing leading `/' from member names\n");
    assert_eq!(
        bare.end(Ended::Exited(2)),
        Err("The command stopped: tar ended with exit status 2.".to_owned())
    );
    assert!(bare.error_lines().is_empty(), "a notice is no error line");
}

#[test]
fn the_names_go_on_standard_input_as_dot_slash_names() {
    let selected = names(&["-rf", "it's", "Ảnh 1", r"back\slash"]);
    assert_eq!(
        String::from_utf8(names_input(ArchiveKind::Zip, &selected)).unwrap(),
        "./-rf\n./it's\n./Ảnh 1\n./back\\slash\n"
    );
    // tar unquotes the names it reads: a backslash goes doubled.
    assert_eq!(
        String::from_utf8(names_input(ArchiveKind::TarGz, &selected)).unwrap(),
        "./-rf\n./it's\n./Ảnh 1\n./back\\\\slash\n"
    );
}

#[test]
fn tar_output_gives_the_pid_and_the_names_with_their_escapes_undone() {
    let mut output = Output::new(Tool::TarCompress);
    // A piece may end in the middle of a line.
    let first = output.hear_output(b"penssh-pid 4242\n./Holiday/\n./Holiday/\\341\\272\\242nh");
    assert_eq!(
        first,
        vec![Line::Pid(4242), Line::Folder("./Holiday/".to_owned())]
    );
    let second = output.hear_output(b" 1.jpg\n./Holiday/new\\nline\n./-dash\n");
    assert_eq!(
        second,
        vec![
            Line::File("./Holiday/Ảnh 1.jpg".to_owned()),
            Line::File("./Holiday/new\nline".to_owned()),
            Line::File("./-dash".to_owned()),
        ]
    );
    assert_eq!(output.pid(), Some(4242));
    assert_eq!(output.files(), 3);
    // A later line that looks like the pid line is a name.
    assert_eq!(
        output.hear_output(b"penssh-pid 1\n"),
        vec![Line::File("penssh-pid 1".to_owned())]
    );
}

#[test]
fn zip_and_unzip_lines_name_files_and_folders() {
    let mut zip = Output::new(Tool::ZipCompress);
    let lines = zip.hear_output(
        b"penssh-pid 7\n  adding: Holiday/ (stored 0%)\n  adding: Holiday/a (1).txt (deflated 61%)\n  adding: Holiday/link (stored 0%)\nzip warning: x\n",
    );
    assert_eq!(
        lines,
        vec![
            Line::Pid(7),
            Line::Folder("Holiday/".to_owned()),
            Line::File("Holiday/a (1).txt".to_owned()),
            Line::File("Holiday/link".to_owned()),
            Line::Other,
        ]
    );
    let mut unzip = Output::new(Tool::UnzipExtract);
    let lines = unzip.hear_output(
        "penssh-pid 8\nArchive:  /srv/site.zip\n   creating: /srv/out/site/\n  inflating: /srv/out/site/Ảnh.jpg  \n extracting: /srv/out/site/empty.txt  \n    linking: /srv/out/site/l  -> a.txt \nfinishing deferred symbolic links:\n"
            .as_bytes(),
    );
    assert_eq!(
        lines,
        vec![
            Line::Pid(8),
            Line::Other,
            Line::Folder("/srv/out/site/".to_owned()),
            Line::File("/srv/out/site/Ảnh.jpg".to_owned()),
            Line::File("/srv/out/site/empty.txt".to_owned()),
            Line::File("/srv/out/site/l".to_owned()),
            Line::Other,
        ]
    );
    assert_eq!(unzip.files(), 3);
    assert_eq!(unzip.last_new(), Some("/srv/out/site/l"));
}

#[test]
fn tar_file_exists_lines_are_kept_files() {
    let mut output = Output::new(Tool::TarExtract);
    output.hear_output(b"penssh-pid 9\na.txt\nb\\:c d\nnew.txt\n");
    output.hear_errors(
        b"tar: a.txt: Cannot open: File exists\ntar: b\\:c d: Cannot open: File exists\n",
    );
    assert_eq!(output.files(), 3);
    assert_eq!(output.kept(), 2);
    assert_eq!(output.last_new(), Some("new.txt"));
    // A refusal of the last named file: nothing is left cut.
    output.hear_output(b"x.txt\n");
    output.hear_errors(b"tar: x.txt: Cannot open: File exists\n");
    assert_eq!(output.last_new(), None);
    // A link that exists is kept too (GNU tar 1.35 says so in its own words).
    output.hear_output(b"./src/l\n");
    output.hear_errors(b"tar: ./src/l: Cannot create symlink to 'a.txt': File exists\n");
    assert_eq!(output.kept(), 4);
    assert_eq!(output.last_new(), None);
    output.hear_errors(b"tar: Exiting with failure status due to previous errors\n");
    assert_eq!(output.end(Ended::Exited(2)), Ok(()), "only kept files");
    // Another error that ends in "File exists" is no kept file.
    let mut other = Output::new(Tool::TarExtract);
    other.hear_errors(b"tar: d: Cannot mkdir: File exists\n");
    assert_eq!(other.kept(), 0);
    assert_eq!(
        other.end(Ended::Exited(2)),
        Err("tar: d: Cannot mkdir: File exists".to_owned())
    );
}

#[test]
fn the_exit_status_rules() {
    // tar extract: 0, or 2 with only kept files, is Done.
    let mut tar = Output::new(Tool::TarExtract);
    assert_eq!(tar.end(Ended::Exited(0)), Ok(()));
    tar.hear_errors(b"tar: a: Cannot open: File exists\ntar: \\303\\251t\\303\\251: Cannot open: Permission denied\ntar: Exiting with failure status due to previous errors\n");
    assert_eq!(
        tar.end(Ended::Exited(2)),
        Err("tar: été: Cannot open: Permission denied".to_owned()),
        "another error fails the row with the first line that is not a kept file"
    );
    let bare = Output::new(Tool::TarExtract);
    assert_eq!(
        bare.end(Ended::Exited(2)),
        Ok(()),
        "exit 2 without other lines"
    );
    assert_eq!(
        bare.end(Ended::Exited(1)),
        Err("The command stopped: tar ended with exit status 1.".to_owned())
    );
    // unzip: 0 and 1 (warnings) are Done.
    let mut unzip = Output::new(Tool::UnzipExtract);
    assert_eq!(unzip.end(Ended::Exited(1)), Ok(()));
    unzip.hear_errors(b"unzip:  cannot find zipfile directory in one of x.zip\n");
    assert_eq!(
        unzip.end(Ended::Exited(9)),
        Err("unzip:  cannot find zipfile directory in one of x.zip".to_owned())
    );
    // tar compress: 1 ("file changed as we read it") is Done, its message kept for the Log.
    let mut compress = Output::new(Tool::TarCompress);
    compress.hear_errors(b"tar: ./log/app.log: file changed as we read it\n");
    assert_eq!(compress.end(Ended::Exited(1)), Ok(()));
    assert_eq!(
        compress.error_lines(),
        ["tar: ./log/app.log: file changed as we read it".to_owned()]
    );
    assert_eq!(
        compress.end(Ended::Exited(2)),
        Err("tar: ./log/app.log: file changed as we read it".to_owned())
    );
    // zip: only 0.
    let zip = Output::new(Tool::ZipCompress);
    assert_eq!(zip.end(Ended::Exited(0)), Ok(()));
    assert_eq!(
        zip.end(Ended::Exited(18)),
        Err("The command stopped: zip ended with exit status 18.".to_owned())
    );
    // No exit status, or a refused exec.
    assert_eq!(
        zip.end(Ended::Closed),
        Err(CONNECTION_LOST.to_owned()),
        "no exit status: the connection broke"
    );
    assert_eq!(
        Output::new(Tool::UnzipExtract).end(Ended::Refused),
        Err("The command stopped: the server did not run unzip.".to_owned())
    );
    assert_eq!(
        command_stopped("Connection reset by the server."),
        "The command stopped: connection reset by the server."
    );
}

#[test]
fn a_cut_file_is_deleted_only_inside_the_destination() {
    assert_eq!(
        leftover_path(Tool::TarExtract, "/srv/out", "./site/a.txt").as_deref(),
        Some("/srv/out/site/a.txt")
    );
    assert_eq!(
        leftover_path(Tool::TarExtract, "/", "etc/x").as_deref(),
        Some("/etc/x")
    );
    assert_eq!(leftover_path(Tool::TarExtract, "/srv/out", "../x"), None);
    assert_eq!(
        leftover_path(Tool::TarExtract, "/srv/out", "a/../../b"),
        None
    );
    assert_eq!(leftover_path(Tool::TarExtract, "/srv/out", "/etc/x"), None);
    assert_eq!(
        leftover_path(Tool::UnzipExtract, "/srv/out", "/srv/out/Ảnh.jpg").as_deref(),
        Some("/srv/out/Ảnh.jpg")
    );
    assert_eq!(
        leftover_path(Tool::UnzipExtract, "/srv/out", "/srv/outside/x"),
        None
    );
    assert_eq!(
        leftover_path(Tool::UnzipExtract, "/srv/out", "/srv/out/../x"),
        None
    );
    assert_eq!(leftover_path(Tool::ZipCompress, "/srv/out", "x"), None);
}

#[test]
fn checking_counts_files_links_and_sizes_for_the_bar() {
    let tree = FakeFs::default()
        .folder("/srv", 1)
        .folder("/srv/Holiday", 2)
        .file("/srv/Holiday/a.txt", 5)
        .folder("/srv/Holiday/sub", 3)
        .file("/srv/Holiday/sub/b.txt", 7)
        .link("/srv/Holiday/to-sub", "/srv/Holiday/sub")
        .link("/srv/Holiday/broken", "/srv/gone")
        .file("/srv/index.php", 11);
    let tree = Arc::new(tree);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let plan = runtime.block_on(check_compress(
        &tree,
        "/srv",
        &names(&["Holiday", "index.php"]),
    ));
    // a.txt, b.txt, index.php, and the two links the tools store as links.
    assert_eq!(plan.files, 5);
    assert_eq!(plan.bytes, 23);
    assert_eq!(plan.size_of("./Holiday/sub/b.txt"), 7);
    assert_eq!(plan.size_of("Holiday/a.txt"), 5);
    assert_eq!(plan.size_of("./index.php"), 11);
    assert_eq!(plan.size_of("./Holiday/to-sub"), 0);
}
