use super::*;
use std::{
    cell::Cell,
    fmt::Write as _,
    io::{Cursor, Read},
    time::Instant,
};

#[cfg(windows)]
const ROOT: &str = r"D:\Work";
#[cfg(not(windows))]
const ROOT: &str = "/Work";

fn found(index: &Index, q: &str, folder: bool) -> Matches {
    index.search(q, folder, 60, || false).unwrap()
}

#[test]
fn categories_apply_before_truncation_and_survive_snapshot_rebuilds() {
    let mut db = Index::default();
    let root = Path::new(ROOT);
    for i in 0..140 {
        db.add(root, &format!("采购合同-{i:03}.bin"), false);
    }
    for (name, directory) in [
        ("采购合同.PDF", true),
        ("采购合同-签署.pdf", false),
        ("采购合同-补充.DOCX", false),
        ("采购合同-截图.HEIC", false),
        ("采购合同-记录.md", false),
        ("采购合同-附件.TAR.GZ", false),
    ] {
        db.add(root, name, directory);
    }
    let mut bytes = Vec::new();
    db.write_to(&mut bytes).unwrap();
    let restored = Index::read_from(&bytes[..]).unwrap();
    for index in [&db, &restored] {
        for (kind, expected) in [
            (FileScope::Folders, "采购合同.PDF"),
            (FileScope::Pdf, "采购合同-签署.pdf"),
            (FileScope::Documents, "采购合同-补充.DOCX"),
            (FileScope::Images, "采购合同-截图.HEIC"),
            (FileScope::Text, "采购合同-记录.md"),
            (FileScope::Archives, "采购合同-附件.TAR.GZ"),
        ] {
            let hits =
                Index::search_verified([index], "cght", kind, 1, || false, |_| true).unwrap();
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].path, root.join(expected));
        }
        let hits = Index::search_verified([index], ".pdf", FileScope::Text, 60, || false, |_| true)
            .unwrap();
        assert!(hits.is_empty());
    }
}

#[test]
fn matching_spans_are_bound_to_original_characters_including_phrase_readings() {
    for (name, term, expected) in [
        ("📎实验室_采购合同_2026", "cght", "采购合同"),
        ("采购合同", "aigou", "采购"),
        ("重要_重庆文件", "cqwj", "重庆文件"),
        ("２０２６－合同", "2026", "２０２６"),
        ("Visual Studio Code", "studio co", "Studio Co"),
        ("采 购-合同", "cght", "采 购-合同"),
    ] {
        assert_eq!(&name[match_span(name, term, true).unwrap()], expected);
    }
    assert_eq!(match_span("采购合同", "cght", false), None);
    assert_eq!(match_span("采购合同", " ", true), None);
    assert_eq!(match_span("采购合同", "unrelated", true), None);
}

#[test]
fn fold_preserves_ascii_and_mixed_input_rules() {
    let ascii: String = (0..=127).map(char::from).collect();
    let expected: String = ascii
        .chars()
        .filter(|c| !c.is_whitespace())
        .flat_map(char::to_lowercase)
        .map(|c| if c == '\\' { '/' } else { c })
        .collect();
    let mut out = String::from("previous query");
    fold(&ascii, &mut out);
    assert_eq!(out, expected);
    fold("Ｆoo　＼文档\\Été。ＰＤＦ", &mut out);
    assert_eq!(out, "foo/文档/été.pdf");
}

#[test]
fn casing_never_changes_file_ranks_or_original_paths() {
    let root = Path::new(ROOT);
    let parent = root.join("My Docs");
    let mut db = Index::default();
    db.add(root, "My Docs", true);
    db.add(&parent, "Report Draft.Pdf", false);
    db.add(&parent, "RePorT.PDF", false);
    db.add(&parent, "报告V2.pDf", false);
    db.add(&parent, "XML Tool.ZIP", false);
    for q in [
        "report.pdf",
        "RePorT.PdF",
        r"myDOCS\rePORT.Pdf",
        "ＭＹＤＯＣＳ／ＲＥＰＯＲＴ。ＰＤＦ",
    ] {
        let hits = Index::search_verified([&db], q, false, 60, || false, |_| true).unwrap();
        assert_eq!(hits, [db.hit(2), db.hit(1)], "{q}");
        assert_eq!(hits[0].path, parent.join("RePorT.PDF"));
    }
    assert_eq!(found(&db, "mYDoCs", true).hits, [db.hit(0)]);
    assert_eq!(found(&db, "XmLtOoL.zIp", false).hits, [db.hit(4)]);
    for q in ["bGV2.PdF", "BaOgAoV2.pDf", "ＭｙＤｏｃｓ BGv2 .PDF"] {
        assert_eq!(found(&db, q, false).hits, [db.hit(3)], "{q}");
    }
}

#[test]
fn numeric_words_do_not_bridge_punctuation_in_readings() {
    let root = Path::new(ROOT);
    let mut db = Index::default();
    db.add(root, "音乐收藏 2022-0260022.docx", false);
    db.add(root, "音乐收藏 2026.DOCX", false);
    db.add(root, "音乐收藏 ２０２６", true);
    db.add(&root.join("2026"), "草稿.docx", false);
    assert_eq!(
        found(&db, "2026", false).hits,
        [db.hit(1), db.hit(2), db.hit(3)]
    );
    assert_eq!(found(&db, "２０２６", true).hits, [db.hit(2)]);
    assert_eq!(found(&db, "音乐 2026", false).hits, [db.hit(1), db.hit(2)]);
    for q in ["2026.docx", "YYSC ２０２６ .DoCx", "YYSC2026.docx"] {
        assert_eq!(found(&db, q, false).hits, [db.hit(1)], "{q}");
    }
    assert_eq!(found(&db, "2026 .docx", false).hits, [db.hit(1), db.hit(3)]);
}

#[test]
fn title_path_suffix_and_spoken_forms() {
    let project = Path::new(ROOT).join("文档").join("上海");
    let mut index = Index::default();
    index.add(&project, "年度报告草稿.PDF", false);
    index.add(&project, "报告.pdf", false);
    index.add(&project, "报告", true);
    index.add(&project, "发行.2", true);
    index.add(&project, "重启工具.zip", false);
    index.add(&project, "Ｍix 版.TXT", false);
    index.add(Path::new(ROOT), "报告.pdf", false);
    assert_eq!(index.parents().count(), 2);
    for (q, count, top) in [
        ("报告", 4, "报告.pdf"),
        ("报告.pdf", 3, "报告.pdf"),
        ("文档/上海/报告.pdf", 2, "报告.pdf"),
        (r"文档\上海\.pdf", 2, "年度报告草稿.PDF"),
        ("上海 报告 .pdf", 2, "报告.pdf"),
        ("百度 报告", 0, ""),
        ("bg", 4, "报告.pdf"),
        ("baogao", 4, "报告.pdf"),
        ("ndbgcg.PDF", 1, "年度报告草稿.PDF"),
        ("chongqigongju", 1, "重启工具.zip"),
        ("cqgj.zip", 1, "重启工具.zip"),
        ("mix版。ＴＸＴ", 1, "Ｍix 版.TXT"),
        (".ZIP", 1, "重启工具.zip"),
        ("发行.2", 1, "发行.2"),
    ] {
        let result = found(&index, q, false);
        assert_eq!(result.count, count, "{q} {result:?}");
        if count != 0 {
            assert_eq!(result.hits[0].path, project.join(top), "{q}");
        }
    }
    let report = found(&index, "报告", true);
    assert_eq!(report.count, 1);
    assert!(report.hits[0].is_dir);
    assert_eq!(report.alternatives, 0);
    let pdf = found(&index, ".pdf", true);
    assert_eq!((pdf.count, pdf.alternatives), (0, 3));
}

#[test]
fn globally_ranked_across_partitions_and_cancelled_work_is_isolated() {
    let mut a = Index::default();
    let mut b = Index::default();
    let root = Path::new(ROOT);
    for i in 0..4099 {
        a.add(root, &format!("target-{i:04}.docx"), false);
    }
    b.add(&root.join("second"), "target.docx", false);
    let result = Index::search_many([&a, &b], "target", false, 2, || false).unwrap();
    assert_eq!(result.hits.len(), 2);
    assert_eq!(result.count, 4100);
    assert_eq!(result.hits[0].path, b.hit(0).path);
    assert_eq!(result.hits[1].path, a.hit(0).path);
    let calls = Cell::new(0);
    assert!(
        a.search("target", false, 60, || {
            calls.set(calls.get() + 1);
            calls.get() >= 4
        })
        .is_none()
    );
    assert!(a.search("", false, 1, || true).is_none());
    assert_eq!(found(&a, ".docx", false).count, 4099);
    let zero = a.search("", false, 0, || false).unwrap();
    assert!(zero.hits.is_empty());
    assert_eq!(zero.count, 4099);
}

#[test]
fn verified_hits_refill_in_rank_order_across_roots_without_rechecking() {
    let root = Path::new(ROOT);
    let mut a = Index::default();
    let mut b = Index::default();
    a.add(root, "other-target.txt", false);
    for i in 0..130 {
        a.add(root, &format!("target-{i}.txt"), false);
    }
    for name in ["target-more.txt", "target-last.txt", "target.txt"] {
        b.add(&root.join("second"), name, false);
    }
    let mut seen = Vec::new();
    let result = Index::search_verified(
        [&a, &b],
        "target",
        false,
        3,
        || false,
        |hit| {
            seen.push(hit.path.clone());
            hit.path.parent() != Some(root) || hit.path.ends_with("target-129.txt")
        },
    )
    .unwrap();
    assert_eq!(result, [b.hit(2), a.hit(130), b.hit(0)]);
    assert_eq!(seen.len(), 132);
    assert_eq!(seen[0], b.hit(2).path);
    assert_eq!(seen.last(), Some(&b.hit(0).path));
    assert_eq!(
        seen.iter().collect::<std::collections::HashSet<_>>().len(),
        seen.len()
    );

    // A grouped suffix query records a mask spanning several rows at a time.
    let stop = Cell::new(false);
    let mut calls = 0;
    let result = Index::search_verified(
        [&a],
        ".txt",
        false,
        3,
        || stop.replace(false),
        |_| {
            calls += 1;
            stop.set(calls == 66);
            calls == 1
        },
    );
    assert!(result.is_none());
    assert_eq!(calls, 66);
}

#[cfg(windows)]
#[test]
fn cold_only_breaks_ties_and_reads_pinyin_on_demand() {
    let system = PathBuf::from(std::env::var("SystemRoot").unwrap());
    let parent = system.join("WinSxS").join("Test");
    let root = Path::new(ROOT);
    for folder in [
        "WinSxS",
        "Installer",
        r"System32\DriverStore\FileRepository",
        r"SoftwareDistribution\Download",
    ] {
        assert!(cold(system.join(folder).to_str().unwrap()));
    }
    for folder in [
        "System32",
        "Fonts",
        "WinSxS-copy",
        r"System32\DriverStore",
        r"SoftwareDistribution\Downloader",
    ] {
        assert!(!cold(system.join(folder).to_str().unwrap()));
    }
    assert!(!cold(r"D:\Work\Windows\WinSxS"));
    let mut db = Index::default();
    db.add(&parent, "修复清单.xml", false);
    db.add(&parent, "driver-01.dll", false);
    db.add(root, "driver-01.dll", false);
    db.add(root, "修复清单-01.xml", false);
    assert_eq!(db.keys.len(), 1);
    for query in [
        "修复清单",
        "xfqd",
        "xiufuqingdan",
        "driver-01",
        "driver-01.dll",
        r"winsxs\test\driver",
    ] {
        assert!(
            found(&db, query, false).hits[0].path.starts_with(&parent),
            "{query}"
        );
    }
    let result = found(&db, "driver", false);
    assert_eq!(result.count, 2);
    assert!(result.hits[0].path.starts_with(root));
}

#[test]
fn refuses_invalid_components_and_preserves_drive_roots() {
    let root = Path::new(ROOT);
    let mut db = Index::default();
    for parent in [
        PathBuf::from("relative"),
        root.join(".."),
        root.join("../escape"),
    ] {
        db.add(&parent, "file", false);
    }
    for name in [
        "",
        ".",
        "..",
        "/foreign",
        "../../escape",
        "a/b",
        "embedded\0null",
        &"x".repeat(MAX_LEAF + 1),
    ] {
        db.add(root, name, false);
    }
    #[cfg(windows)]
    {
        for parent in [
            r"\\server\share",
            r"\\?\C:\test",
            r"\\.\C:\",
            r"C:\..\escape",
            r"C:\dir\NUL",
            r"C:\test:stream",
        ] {
            db.add(Path::new(parent), "x", false);
        }
        for name in [
            r"x\y",
            r"C:\foreign",
            "C:file",
            "file:stream",
            "foo.",
            "com9.txt",
            "nul",
            "AUX",
            ". ",
            "LPT².log",
        ] {
            db.add(root, name, false);
        }
    }
    assert!(db.is_empty());
    db.add(root.ancestors().last().unwrap(), "folder", true);
    assert_eq!(db.len(), 1);
}

#[test]
fn long_names_preserve_pinyin_and_exact_spelling_across_restores() {
    // A long valid Windows leaf can need more than 255 bytes per reading.
    let parent = Path::new(ROOT)
        .join("中文目录".repeat(40))
        .join("Path".repeat(50));
    let leaf = format!("{}报告.pdf", "创".repeat(245));
    let mut db = Index::default();
    db.add(&parent, &leaf, false);
    db.add(&parent, "other.pdf", false);
    let mut bytes = Vec::new();
    db.write_to(&mut bytes).unwrap();
    let loaded = Index::read_from(&bytes[..]).unwrap();
    for q in [&leaf, &"chuang".repeat(240), &"c".repeat(240)] {
        let result = found(&loaded, q, false);
        assert_eq!(result.count, 1);
        assert_eq!(result.hits[0].path, parent.join(&leaf));
    }
}

#[test]
fn a_matching_checksum_does_not_authorize_path_traversal() {
    let mut db = Index::default();
    db.add(Path::new(ROOT), "12345", false);
    let mut data = Vec::new();
    db.write_to(&mut data).unwrap();
    let end = data.len() - 8;
    data[end - 5..end].copy_from_slice(b"../ab");
    let digest = data[8..end].iter().fold(0xcbf29ce484222325u64, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x100000001b3)
    });
    data[end..].copy_from_slice(&digest.to_le_bytes());
    assert!(Index::read_from(&data[..]).is_err());
}

#[test]
fn snapshot_rejects_corruption_and_preserves_stream_boundaries() {
    let mut db = Index::default();
    let mut empty = Vec::new();
    db.write_to(&mut empty).unwrap();
    assert!(Index::read_from(&empty[..]).unwrap().is_empty());
    db.add(Path::new(ROOT), "abcdef", true);
    let mut data = Vec::new();
    db.write_to(&mut data).unwrap();
    for i in 0..data.len() {
        assert!(Index::read_from(&data[..i]).is_err());
        let mut changed = data.clone();
        changed[i] ^= 1;
        assert!(Index::read_from(&changed[..]).is_err(), "{i}");
    }
    for offset in [8, 12, 16, 20 + ROOT.len()] {
        let mut oversized = data.clone();
        oversized[offset..offset + 4].fill(255);
        assert!(Index::read_from(&oversized[..]).is_err());
    }
    let buffer = [data.as_slice(), empty.as_slice()].concat();
    assert!(Index::read_from(&buffer[..]).is_err());
    let mut stream = Cursor::new(buffer);
    let first = Index::read_from(stream.by_ref().take(data.len() as u64)).unwrap();
    assert_eq!(first.hit(0), db.hit(0));
    assert!(Index::read_from(stream).unwrap().is_empty());
}

// Synthetic names only. Never enumerate user files for the scale benchmark.
fn corpus(n: usize) -> Index {
    shaped_corpus(n, 128, false)
}

fn shaped_corpus(n: usize, group_size: usize, deep: bool) -> Index {
    let mut db = Index::default();
    let mut name = String::new();
    let system = std::env::var("SystemRoot").unwrap_or_else(|_| ROOT.into());
    for group in 0..n.div_ceil(group_size) {
        let low = matches!(group % 10, 1 | 5 | 8);
        let parent = if low {
            Path::new(&system).join("WinSxS")
        } else {
            Path::new(ROOT).join("项目")
        }
        .join(if deep { format!("projects/long_directory_name/workspace/assets/generated/levels/region_23/{group:07}") } else {format!("{group:05}")});
        for i in group * group_size..n.min((group + 1) * group_size) {
            let seed = i.wrapping_mul(2654435761) & 0xffff_ffff;
            let title = if low {
                if seed % 100 < 2 {
                    "组件清单"
                } else {
                    ["driver", "service", "package", "update"][seed % 4]
                }
            } else if seed % 100 < 28 {
                ["年度报告", "报告设计", "会议记录", "设计文稿"][seed % 4]
            } else {
                [
                    "notebook", "build", "report", "archive", "main", "backup", "public", "index",
                ][seed % 8]
            };
            let dir = seed / 128 % 10 == 0;
            name.clear();
            write!(name, "{title}_{i:07}").unwrap();
            if !dir {
                name.push('.');
                name.push_str(if low {
                    "dll"
                } else {
                    ["txt", "pdf", "docx", "png", "json"][seed / 128 % 5]
                });
            }
            db.add(&parent, &name, dir);
        }
    }
    assert_eq!(db.len(), n);
    db
}

fn disable_name_prefilter(index: &mut Index) {
    for block in &mut index.blocks {
        block.planes[..DIRECTORY].fill(u64::MAX);
    }
}

#[test]
fn candidate_bitmaps_match_full_scan_across_group_and_block_edges() {
    let mut db = corpus(4099);
    let mut bytes = Vec::new();
    db.write_to(&mut bytes).unwrap();
    let regular = Index::read_from(&bytes[..]).unwrap();
    disable_name_prefilter(&mut db);
    for text in [
        "",
        "d",
        "driver",
        "报",
        "报告",
        "BAOGAO",
        "bg",
        "bg.pdf",
        "设计",
        "sj",
        "zjqd",
        "项目/00",
        "00000 报告",
        "0",
        "345",
        "zzz",
        ".dll",
        ".json",
    ] {
        for folders in [true, false] {
            let expected = db.search(text, folders, db.len(), || false).unwrap();
            let actual = regular.search(text, folders, db.len(), || false).unwrap();
            assert_eq!(actual.count, expected.count, "{text}");
            assert_eq!(actual.alternatives, expected.alternatives, "{text}");
            assert_eq!(actual.hits, expected.hits, "{text}");
        }
    }
}

#[test]
fn parallel_query_keeps_rank_and_refills_after_rejected_candidates() {
    let mut bytes = Vec::new();
    corpus(260_000).write_to(&mut bytes).unwrap();
    let indexes = Index::read_parts(&bytes[..], 16_384).unwrap();
    for (query, scope) in [
        ("报告", FileScope::All),
        ("bg", FileScope::Pdf),
        ("d", FileScope::All),
        ("ri", FileScope::Folders),
        (".pdf", FileScope::All),
        (".txt", FileScope::Text),
        (".exe", FileScope::Pdf),
    ] {
        let mut a = 0;
        let mut b = 0;
        let serial = Index::search_verified(
            &indexes,
            query,
            scope,
            60,
            || false,
            |_| {
                a += 1;
                a > 80
            },
        )
        .unwrap();
        let ranked = Index::search_segments(
            &indexes,
            query,
            scope,
            60,
            || false,
            |_| {
                b += 1;
                b > 80
            },
        )
        .unwrap();
        assert_eq!(serial, ranked);
        assert_eq!(a, b);
    }
    assert!(
        Index::search_segments(&indexes, "bg", FileScope::All, 60, || true, |_| true).is_none()
    );
}

#[test]
fn shared_parent_keys_keep_full_paths_and_boundary_matches() {
    let mut db = Index::default();
    let base = Path::new(ROOT).join("LONG directory").join("项目库");
    for leaf in ["企划", "原画", "剪辑"] {
        db.add(&base.join(leaf), "阶段报告.pdf", false);
    }
    assert_eq!(db.prefixes.len(), 1);
    for term in [
        "项目库/原画/报告",
        "LONGdirectory/项目库/原画/bg",
        "项目库 原画 .pdf",
        "原画 报告",
    ] {
        let hit = found(&db, term, false);
        assert_eq!(hit.count, 1, "{term}");
        assert_eq!(hit.hits[0].path, base.join("原画").join("阶段报告.pdf"));
    }
    assert_eq!(found(&db, "项目库", false).count, 3);
    assert_eq!(found(&db, "目库原画", false).count, 0);
}

#[test]
fn segmented_snapshots_preserve_order_across_parent_and_block_boundaries() {
    let db = corpus(3457);
    let mut bytes = vec![];
    db.write_to(&mut bytes).unwrap();
    let segments = Index::read_parts(&bytes[..], 1025).unwrap();
    assert_eq!(segments.len(), 4);
    let mut merged = vec![];
    Index::write_parts(&segments.iter().collect::<Vec<_>>(), &mut merged).unwrap();
    let restored = Index::read_from(&merged[..]).unwrap();
    assert!(db.same_rows(&restored));
    assert!(!db.same_rows(&segments[0]));
    let mut file = Index::default();
    let mut dir = Index::default();
    file.add(Path::new(ROOT), "sample", false);
    dir.add(Path::new(ROOT), "sample", true);
    assert!(!file.same_rows(&dir));
    for word in ["报告", "bg", ".docx", "0", "d"] {
        let original = found(&db, word, false);
        let current = Index::search_many(&segments, word, false, 60, || false).unwrap();
        assert_eq!(original.count, current.count);
        assert_eq!(original.hits, current.hits);
        assert_eq!(original.hits, found(&restored, word, false).hits);
    }
}

#[test]
#[ignore = "Manual release measurement with 6.1 million simulated rows"]
fn measure_local_scale() {
    for (size, deep) in [(128, false), (8, false), (8, true)] {
        let count = 6_116_077;
        let db = shaped_corpus(count, size, deep);
        let mut bytes = Vec::new();
        db.write_to(&mut bytes).unwrap();
        drop(db);
        let start = Instant::now();
        let parts = Index::read_parts(&bytes[..], 16_384).unwrap();
        let allocated = parts.iter().map(Index::allocated_bytes).sum::<usize>();
        assert_eq!(parts.iter().map(Index::len).sum::<usize>(), count);
        println!(
            "n={count} group={size} deep={deep} columns={allocated} encoded={} restore_ms={}",
            bytes.len(),
            start.elapsed().as_millis()
        );
        drop(bytes);
        for word in ["报告", "bg", "baogao", "d", "zzzz"] {
            let check = Index::search_many(&parts, word, false, 60, || false).unwrap();
            let mut times = [0; 20];
            for elapsed in &mut times {
                let start = Instant::now();
                let hits =
                    Index::search_segments(&parts, word, FileScope::All, 60, || false, |_| true)
                        .unwrap();
                *elapsed = start.elapsed().as_micros();
                assert_eq!(hits, check.hits);
            }
            times.sort_unstable();
            println!(
                "{word} hits={} p50_us={} p95_us={}",
                check.count, times[9], times[18]
            );
        }
    }
}

#[test]
#[ignore = "Set IGO_FILE_ROWS to 250000, 1000000 or 3000000 for release measurements"]
fn measure_files() {
    let n = std::env::var("IGO_FILE_ROWS").map_or(250_000, |v| v.parse().unwrap());
    assert!(matches!(n, 250_000 | 1_000_000 | 3_000_000));
    let start = Instant::now();
    let db = corpus(n);
    println!(
        "n={n} build_ms={} allocated={} aliases={}",
        start.elapsed().as_millis(),
        db.allocated_bytes(),
        db.keys.len()
    );
    let mut data = Vec::new();
    let start = Instant::now();
    db.write_to(&mut data).unwrap();
    println!(
        "write_ms={} bytes={}",
        start.elapsed().as_millis(),
        data.len()
    );
    drop(db);
    let start = Instant::now();
    let mut db = Index::read_from(&data[..]).unwrap();
    println!(
        "read_ms={} allocated={}",
        start.elapsed().as_millis(),
        db.allocated_bytes()
    );
    drop(data);
    let inputs = [
        "报告",
        "baogao",
        "bg",
        "driver",
        "d",
        "zzzz",
        "项目/00000/报告",
    ];
    let mut expected = Vec::new();
    for filtered in [true, false] {
        if !filtered {
            disable_name_prefilter(&mut db);
        }
        for (i, query) in inputs.iter().enumerate() {
            let check = found(&db, query, false);
            let mut times = Vec::new();
            for _ in 0..20 {
                let start = Instant::now();
                let result = found(&db, query, false);
                times.push(start.elapsed().as_micros());
                assert_eq!(result.count, check.count);
                assert_eq!(result.hits, check.hits);
            }
            times.sort_unstable();
            println!(
                "filter={filtered} query={query} hits={} p50_us={} p95_us={}",
                check.count, times[9], times[18]
            );
            if filtered {
                expected.push(check);
            } else {
                assert_eq!(check.count, expected[i].count);
                assert_eq!(check.hits, expected[i].hits);
            }
        }
    }
}
