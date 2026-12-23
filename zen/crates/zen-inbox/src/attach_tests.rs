use std::os::unix::fs::{PermissionsExt, symlink};

use chrono::{Local, TimeZone};

use super::*;

struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Dir {
        let d = std::env::temp_dir().join(format!("zen-attach-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        assert!(fs::create_dir_all(&d).is_ok());
        Dir(fs::canonicalize(&d).unwrap_or(d))
    }

    fn at(&self, rel: &str) -> String {
        self.0.join(rel).display().to_string()
    }

    fn write(&self, rel: &str, n: u64) -> String {
        let p = self.0.join(rel);
        let made = p
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|()| File::create(&p))
            .and_then(|f| f.set_len(n));
        assert!(made.is_ok(), "{rel}: {made:?}");
        p.display().to_string()
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn items(paths: &[String], have: Usage) -> std::result::Result<Vec<Source>, Refusal> {
    resolve(paths, Some(ITEM_TYPES), have)
}

fn why<T: std::fmt::Debug>(r: std::result::Result<T, Refusal>) -> Option<Reason> {
    r.err().map(|e| e.reason)
}

fn mode(p: &Path) -> u32 {
    fs::symlink_metadata(p).map_or(0, |m| m.permissions().mode() & 0o777)
}

fn names(files: &[Source]) -> Vec<(&str, &str)> {
    files.iter().map(|f| (f.name.as_str(), f.kind)).collect()
}

#[test]
fn types_and_missing_sources() {
    let d = Dir::new("types");
    let png = d.write("a.PNG", 5);
    let txt = d.write("a.txt", 5);
    let got = items(&[png], Usage::default()).unwrap_or_default();
    assert_eq!(names(&got), [("a.PNG", "image")]);
    assert_eq!(
        items(std::slice::from_ref(&txt), Usage::default())
            .err()
            .map(|e| e.to_string())
            .as_deref(),
        Some("a.txt: type not allowed (png jpg jpeg gif webp svg mmd)")
    );
    let pasted = resolve(&[txt], None, Usage::default()).unwrap_or_default();
    assert_eq!(names(&pasted), [("a.txt", "file")]);
    assert_eq!(
        why(items(&[d.at("nope.png")], Usage::default())),
        Some(Reason::Missing)
    );
    let folder = resolve(&[d.at("")], None, Usage::default());
    assert_eq!(why(folder), Some(Reason::NotRegular));
    let device = resolve(&["/dev/null".into()], None, Usage::default());
    assert_eq!(why(device), Some(Reason::NotRegular));
}

#[test]
fn caps_count_what_the_item_holds() {
    let d = Dir::new("caps");
    let none = Usage::default();
    assert!(items(&[d.write("ok.png", MAX_FILE)], none).is_ok());
    let big = items(&[d.write("big.png", MAX_FILE + 1)], none);
    assert_eq!(why(big), Some(Reason::TooBig));
    let many: Vec<String> = (0..=MAX_COUNT)
        .map(|i| d.write(&format!("m/{i}.png"), 1))
        .collect();
    assert!(items(&many[..MAX_COUNT], none).is_ok());
    assert_eq!(why(items(&many, none)), Some(Reason::TooMany));
    let held = Usage {
        count: MAX_COUNT - 1,
        bytes: 0,
    };
    assert_eq!(why(items(&many[..2], held)), Some(Reason::TooMany));
    let three: Vec<String> = (0..3)
        .map(|i| d.write(&format!("t/{i}.png"), MAX_FILE))
        .collect();
    assert!(items(&three[..2], none).is_ok());
    assert_eq!(why(items(&three, none)), Some(Reason::TooLarge));
    let full = |spare| Usage {
        count: 0,
        bytes: MAX_TOTAL - spare,
    };
    assert!(items(&three[..1], full(MAX_FILE)).is_ok());
    assert_eq!(
        why(items(&three[..1], full(MAX_FILE - 1))),
        Some(Reason::TooLarge)
    );
}

#[test]
fn folders_expand_to_their_allowed_files() {
    let d = Dir::new("folder");
    for f in ["f/b.png", "f/a.mmd", "f/notes.txt", "f/sub/deep.png"] {
        d.write(f, 1);
    }
    let got = items(&[d.at("f")], Usage::default()).unwrap_or_default();
    assert_eq!(names(&got), [("a.mmd", "diagram"), ("b.png", "image")]);
    assert!(fs::create_dir_all(d.0.join("empty")).is_ok());
    let empty = items(&[d.at("empty")], Usage::default());
    assert_eq!(why(empty), Some(Reason::EmptyDir));
}

#[test]
fn a_link_is_followed_and_its_target_typed() {
    let d = Dir::new("link");
    let real = d.write("real.png", 3);
    let secret = d.write("id_rsa", 3);
    d.write("dir/ok.png", 1);
    for (target, name) in [
        (real.as_str(), "link.png"),
        (&d.at("gone"), "dangling.png"),
        (&secret, "x.png"),
        (&secret, "dir/y.png"),
    ] {
        assert!(symlink(target, d.0.join(name)).is_ok());
    }
    let got = items(&[d.at("link.png")], Usage::default()).unwrap_or_default();
    assert_eq!(
        got.first().map(|f| f.src.display().to_string()),
        Some(real.clone())
    );
    let gone = items(&[d.at("dangling.png")], Usage::default());
    assert_eq!(why(gone), Some(Reason::Missing));
    for p in [d.at("x.png"), d.at("dir")] {
        assert_eq!(why(items(&[p], Usage::default())), Some(Reason::BadType));
    }
    assert!(resolve(&[d.at("x.png")], None, Usage::default()).is_ok());
}

#[test]
fn copies_are_private_and_never_overwrite() {
    let d = Dir::new("copy");
    let a = d.write("one/shot.png", 4);
    let b = d.write("two/shot.png", 7);
    let files = items(&[a.clone(), b], Usage::default()).unwrap_or_default();
    let dir = d.0.join("attach/n1");
    let stored = copy(&dir, &files).unwrap_or_default();
    let got: Vec<_> = stored.iter().map(|s| (s.name.as_str(), s.bytes)).collect();
    assert_eq!(got, [("shot.png", 4), ("shot-2.png", 7)]);
    let more = copy(&dir, &files[..1]).unwrap_or_default();
    assert_eq!(more.first().map(|s| s.name.as_str()), Some("shot-3.png"));
    assert_eq!(mode(&dir), 0o700);
    for s in &stored {
        assert_eq!(mode(&s.path), 0o600);
    }
    assert!(fs::write(&a, "changed").is_ok());
    assert_eq!(
        stored.first().and_then(|s| fs::read(&s.path).ok()),
        Some(vec![0; 4])
    );
}

#[test]
fn a_failed_copy_leaves_nothing() {
    let d = Dir::new("rollback");
    let paths = [d.write("a.png", 1), d.write("b.png", 1)];
    let files = items(&paths, Usage::default()).unwrap_or_default();
    assert!(fs::remove_file(&paths[1]).is_ok());
    let dir = d.0.join("attach/n1");
    assert!(copy(&dir, &files).is_err());
    assert!(!dir.exists());
}

#[test]
fn names_stay_one_safe_element() {
    for (given, want) in [
        ("list-before.png", "list-before.png"),
        ("my shot (1).png", "my shot (1).png"),
        ("naïve 図.png", "naïve 図.png"),
        ("../../etc/pass", "pass"),
        (".hidden", "hidden"),
        (".png", "png"),
        ("a\0b\nc.png", "a_b_c.png"),
        ("", "file"),
        ("..", "file"),
        ("a:b.png", "a_b.png"),
    ] {
        assert_eq!(sanitize_name(given), want, "{given:?}");
    }
    let long = sanitize_name(&format!("{}.png", "é".repeat(100)));
    assert!(long.len() <= MAX_NAME && long.ends_with("é.png"), "{long}");
}

#[test]
fn removing_touches_only_the_owners_folder() {
    let d = Dir::new("remove");
    let mine = d.write("attach/d7.1/a.png", 1);
    let kept = [
        d.write("attach/d7.1/unlisted.png", 1),
        d.write("attach/n1/b.png", 1),
        d.write("elsewhere/keep.png", 1),
        d.write("stuff/d7.1/c.png", 1),
        d.write("attach/d7.1/sub/n.png", 1),
        d.at("attach/d7.1/link.png"),
    ];
    assert!(symlink(&kept[2], &kept[5]).is_ok());
    let mut listed: Vec<String> = kept[1..].to_vec();
    listed.extend([
        mine.clone(),
        d.at("attach/d7.1/../n1/b.png"),
        "rel.png".into(),
    ]);
    remove_stored("d7.1", &listed);
    for p in &kept {
        assert!(fs::symlink_metadata(p).is_ok(), "{p}");
    }
    assert!(!Path::new(&mine).exists());
    let real = d.write("real/r.png", 1);
    assert!(symlink(d.0.join("real"), d.0.join("attach/n8")).is_ok());
    remove_stored("n8", &[d.at("attach/n8/r.png")]);
    assert!(
        Path::new(&real).exists(),
        "a linked owner folder was followed"
    );
    for bad in ["", "..", "draft", "n", "d1"] {
        let p = d.write(&format!("attach/{bad}/x.png"), 1);
        remove_stored(bad, std::slice::from_ref(&p));
        assert!(Path::new(&p).exists(), "{bad:?}");
    }
    let last = d.write("attach/n5/z.png", 1);
    remove_stored("n5", &[last]);
    assert!(!d.0.join("attach/n5").exists());
}

#[test]
fn drafts_are_numbered_and_pruned_by_their_name() {
    let d = Dir::new("drafts");
    let root = d.0.join("attach");
    let Some(now) = Local.with_ymd_and_hms(2026, 12, 22, 20, 45, 12).earliest() else {
        return;
    };
    let made: Vec<PathBuf> = (0..2).filter_map(|_| new_draft(&root, &now).ok()).collect();
    let got: Vec<_> = made.iter().filter_map(|p| p.file_name()).collect();
    assert_eq!(got, ["20261222-204512-1", "20261222-204512-2"]);
    assert_eq!(mode(&made[0]), 0o700);
    let old = "attach/draft/20261207-204511-1";
    let kept = [
        "attach/draft/20261208-204512-1",
        "attach/draft/20261215-100000-3",
        "attach/draft/20260101-000000-1.keep",
        "attach/draft/notes",
        "attach/d1399.1",
        "attach/n12",
    ];
    for dir in kept.iter().chain([&old]) {
        d.write(&format!("{dir}/f.png"), 1);
    }
    let outside = d.write("outside/f.png", 1);
    let linked = root.join("draft/20200101-000000-1");
    assert!(symlink(d.0.join("outside"), &linked).is_ok());
    assert!(symlink(d.0.join("outside"), d.0.join(old).join("link")).is_ok());
    assert_eq!(prune_drafts(&root, &now).ok(), Some(1));
    assert!(!d.0.join(old).exists());
    for p in kept {
        assert!(d.0.join(p).exists(), "{p}");
    }
    assert!(linked.exists() && Path::new(&outside).exists());
    assert_eq!(prune_drafts(&d.0.join("none"), &now).ok(), Some(0));
}

#[test]
fn a_draft_counts_what_it_holds() {
    let d = Dir::new("used");
    let first: Vec<String> = (0..MAX_COUNT - 1)
        .map(|i| d.write(&format!("s/{i}.bin"), 1))
        .collect();
    let draft = d.0.join("draft");
    let files = resolve(&first, None, Usage::default()).unwrap_or_default();
    assert!(copy(&draft, &files).is_ok());
    let have = used(&draft).unwrap_or_default();
    assert_eq!(
        (have.count, have.bytes),
        (MAX_COUNT - 1, MAX_COUNT as u64 - 1)
    );
    let two = [d.write("t/x.bin", 1), d.write("t/y.bin", 1)];
    assert_eq!(why(resolve(&two, None, have)), Some(Reason::TooMany));
    assert!(resolve(&two[..1], None, have).is_ok());
    assert_eq!(used(&d.0.join("none")).ok(), Some(Usage::default()));
}
