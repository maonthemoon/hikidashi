use super::*;
use std::fs;
use std::time::Instant;

fn tmpdir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("hikidashi-ext-test-{}-{}", std::process::id(), tag));
    let _ = fs::remove_dir_all(&d);
    fs::create_dir_all(&d).unwrap();
    d
}

fn mipi_host() -> ExtHost {
    ExtHost::start(vec![PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../extensions")])
}

fn run(h: &ExtHost, kw: &str, q: &str, cb: Option<&str>) -> Vec<ExtRow> {
    h.search(kw, q, cb.map(|s| s.to_string()), next_gen()).recv().unwrap().rows
}

fn next_gen() -> u64 {
    use std::sync::atomic::AtomicU64;
    static G: AtomicU64 = AtomicU64::new(1);
    G.fetch_add(1, Ordering::SeqCst)
}

#[test]
fn 見本の拡張を読んで行が返る() {
    let h = mipi_host();
    assert!(h.errors().is_empty(), "{:?}", h.errors());
    let l = h.list();
    assert_eq!(l.len(), 1);
    assert_eq!(l[0].keyword, "mipi");
    assert_eq!(l[0].title, "MIPI RFFE");
    assert!(l[0].clipboard);
    let rows = run(&h, "mipi", "6 w 1C 38", None);
    assert_eq!(rows[0].copy, "1001100101110010011100000");
}

/// 帯の箱を`名前:ビット`で並べる
fn band(rows: &[ExtRow]) -> String {
    rows.iter().flat_map(|r| &r.band).map(|g| format!("{}{}:{}", if g.gap { "| " } else { "" }, g.label, g.bits)).collect::<Vec<_>>().join(" ")
}

fn titles(rows: &[ExtRow]) -> Vec<&str> {
    rows.iter().filter(|r| r.band.is_empty()).map(|r| r.title.as_str()).collect()
}

fn copies(row: &ExtRow) -> Vec<(&str, &str)> {
    row.copies.iter().map(|c| (c.label.as_str(), c.text.as_str())).collect()
}

#[test]
fn mipiのビット列を分ける() {
    let h = mipi_host();
    let r = run(&h, "mipi", "10 0110 010 11100 1 00111000 0 0", None);
    let summary = "Register Write · SA 0x6 · Addr 0x1C · Data 0x38";
    let bits = "1001100101110010011100000";
    assert_eq!(band(&r), "SSC:10 | SA:0110 CMD:010 ADDR:11100 P:1 | DATA:00111000 P:0 | B:0");
    assert_eq!(titles(&r), vec![summary]);
    assert_eq!(r[1].subtitle, "SSC + 23 bits · parity OK");
    assert_eq!(
        r[0].band.iter().map(|s| s.kind.as_str()).collect::<Vec<_>>(),
        ["ssc", "sa", "cmd", "addr", "p", "data", "p", "b"],
    );
    for row in &r {
        assert_eq!(row.copy, summary);
        assert!(row.hint.is_none());
        assert!(!row.bad);
        assert_eq!(copies(row), vec![
            ("Copy  Register Write · SA 0x6 · Addr 0x1C · Data 0x38", summary),
            ("Copy bits  1001100101110010011100000", bits),
            ("Copy command frame", "0110010111001"),
            ("Copy address  0x1C", "0x1C"),
            ("Copy data  0x38", "0x38"),
        ]);
    }
    assert!(!format!("{r:?}").contains("PM_TRIG"));
}

#[test]
fn mipiの長さとパリティの誤り() {
    let h = mipi_host();
    let cases = [
        ("100110010111001001110000", "1 more bit (the last B)", "Register Write is SSC + 23 bits. SSC + 22 typed"),
        ("10011001011100100111000000", "1 extra bit", "Register Write is SSC + 23 bits. SSC + 24 typed"),
        ("1001100101110010011100001", "B must be 0", "The bus park cycle is 0"),
        ("10011001011100100111000", "2 more bits", "Register Write is SSC + 23 bits. SSC + 21 typed"),
    ];
    for (bits, title, sub) in cases {
        let r = run(&h, "mipi", bits, None);
        assert_eq!(r.len(), 3);
        assert_eq!((&*r[2].title, &*r[2].subtitle), (title, sub));
        assert!(r[2].bad && r[2].copy.is_empty());
    }
    let r = run(&h, "mipi", "10011001011100100111000", None);
    assert!(band(&r).ends_with("| DATA:00111000"));

    let r = run(&h, "mipi", "1001100101110010011100010", None);
    assert_eq!(r[1].subtitle, "SSC + 23 bits · parity NG · Data frame: P should be 0");
    assert_eq!(r[0].band.iter().filter(|s| s.bad).map(|s| s.label.as_str()).collect::<Vec<_>>(), ["DATA", "P"]);
    let r = run(&h, "mipi", "1001100101110000011100010", None);
    assert_eq!(r[1].subtitle, "SSC + 23 bits · parity NG · Command frame: P should be 1 · Data frame: P should be 0");

    let r = run(&h, "mipi", "0110 0101 1100 1001 1100 000", None);
    assert_eq!((&*r[0].band[0].label, &*r[0].band[0].bits), ("SSC", "01"));
    assert!(r[0].band[0].bad);
    let error = r.iter().find(|row| row.bad).unwrap();
    assert_eq!((&*error.title, &*error.subtitle), ("The SSC must be 10", "Type the bits from the SSC 10"));

    let r = run(&h, "mipi", "010110010111001001110000", None);
    assert_eq!(titles(&r)[1..], ["The SSC must be 10", "1 more bit (the last B)"]);
    assert_eq!(r[3].subtitle, "Register Write is SSC + 23 bits. SSC + 22 typed · Type the bits from the SSC 10");
    assert!(copies(&r[1])[1].1.starts_with("10"));
}

#[test]
fn mipiの複数のパリティ誤りはフレーム名で分かる() {
    let h = mipi_host();
    let mut bits = run(&h, "mipi", "6 ewl 1 0040 12 34", None)[0].copy.clone().into_bytes();
    // SSCとコマンドのあと, アドレス2つとデータ2つのPを反転する.
    for frame in bits[15..].chunks_exact_mut(9) {
        frame[8] = if frame[8] == b'0' { b'1' } else { b'0' };
    }
    let r = run(&h, "mipi", std::str::from_utf8(&bits).unwrap(), None);
    assert_eq!(
        r[1].subtitle,
        "SSC + 50 bits · parity NG · Address frame 1: P should be 1 · Address frame 2: P should be 0 · Data frame 1: P should be 1 · Data frame 2: P should be 0",
    );
    assert_eq!(copies(&r[1])[3], ("Copy address  0x0040", "0x0040"));
}

#[test]
fn mipiのコマンドフレームの途中と未知のコマンド() {
    let h = mipi_host();
    let r = run(&h, "mipi", "10", None);
    assert_eq!(band(&r), "SSC:10");
    assert_eq!(titles(&r), vec!["Next: SA"]);
    let r = run(&h, "mipi", "10 0110 0", None);
    assert_eq!(band(&r), "SSC:10 | SA:0110 CMD:0");
    assert_eq!(r[1].title, "Next: command");
    assert_eq!(r[1].subtitle, "8 more bits for the command frame (SA 4, command 8, parity 1)");
    assert!(!r[1].bad);
    let r = run(&h, "mipi", "10 0110 01011100", None);
    assert_eq!(r[1].title, "Next: P");
    assert_eq!(r[1].subtitle, "1 more bit for the command frame (SA 4, command 8, parity 1)");

    let r = run(&h, "mipi", "10 0110 00010000 0 000", None);
    assert_eq!(band(&r), "SSC:10 | SA:0110 CMD:00010000 P:0");
    assert_eq!(titles(&r), vec!["Unknown command"]);
    assert_eq!(r[1].subtitle, "Command bits 00010000");
    assert!(r[1].bad);
}

#[test]
fn mipiの値からビット列() {
    let h = mipi_host();
    let bits = "1001100101110010011100000";
    for q in ["6 w 1C 38", "sa=6 w addr=1C 38", "6 cmd=w 1C data=0x38"] {
        let r = run(&h, "mipi", q, None);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].copy, bits);
        assert_eq!(r[0].hint.as_deref(), Some("Copy SSC + 23 bits"));
        assert_eq!(copies(&r[0]), vec![
            ("Copy bits  1001100101110010011100000", bits),
            ("Copy command frame", "0110010111001"),
            ("Copy address  0x1C", "0x1C"),
            ("Copy data  0x38", "0x38"),
        ]);
    }
    let cases = [
        ("6 w0 38", "Register 0 Write · SA 0x6 · Data 0x38"),
        ("6 w 1C 38", "Register Write · SA 0x6 · Addr 0x1C · Data 0x38"),
        ("6 r 1C 38", "Register Read · SA 0x6 · Addr 0x1C · Read data 0x38"),
        ("6 ew 1 40 data=12,34", "Extended Register Write · SA 0x6 · Addr 0x40 · Data 0x12 0x34"),
        ("6 er 3 1C FFFFFFFF", "Extended Register Read · SA 0x6 · Addr 0x1C · Read data 0xFF 0xFF 0xFF 0xFF"),
        ("6 ewl bc=1 0040 data=0xA b", "Extended Register Write Long · SA 0x6 · Addr 0x0040 · Data 0x0A 0x0B"),
        ("6 erl 1 0040 AB CD", "Extended Register Read Long · SA 0x6 · Addr 0x0040 · Read data 0xAB 0xCD"),
    ];
    for (q, title) in cases {
        let r = run(&h, "mipi", q, None);
        assert!(r.iter().all(|row| !row.bad && !row.band.is_empty()), "{q}: {r:?}");
        assert!(r[0].copy.starts_with("10"));
        let back = run(&h, "mipi", &r[0].copy, None);
        assert_eq!(band(&r), band(&back), "{q}");
        assert_eq!(titles(&back), vec![title], "{q}");
        assert!(back.last().unwrap().subtitle.ends_with(" · parity OK"), "{q}");
    }

    let r = run(&h, "mipi", "6 er 3 1C FFFFFFFF", None);
    assert_eq!(r[0].copy, "10011000100011000011100001111111111111111111111111111111111110");
    assert_eq!(r[0].hint.as_deref(), Some("Copy SSC + 60 bits"));
    assert_eq!(r.len(), 2);
    assert_eq!(r[0].band.iter().find(|s| s.label == "BC").unwrap().kind, "bc");
    assert_eq!(r[1].band[0].kind, "data");
    assert!(r[1].band[0].gap);
    assert_eq!(r[1].copy, r[0].copy);

    let r = run(&h, "mipi", "6 ew F 40 000102030405060708090A0B0C0D0E0F", None);
    assert_eq!(r.len(), 4);
    assert_eq!(r.iter().map(|row| row.band.iter().filter(|s| s.kind == "data").count()).collect::<Vec<_>>(), [3, 6, 6, 1]);
}

#[test]
fn mipiの読みはデータとbcを省ける() {
    let h = mipi_host();
    let r = run(&h, "mipi", "6 er 3 1C", None);
    assert_eq!(r[0].copy, "1001100010001100001110000");
    assert_eq!(r.len(), 2);
    assert_eq!(r[1].guide[4].text, "DATA…");
    assert_eq!(r[1].guide[4].state, "now");
    assert_eq!(r[0].complete.as_deref(), Some("mipi 6 er 3 1C data="));
    assert_eq!(r[0].complete, r[1].complete);
    let backed = run(&h, "mipi", &r[0].copy, None);
    assert_eq!(titles(&backed), vec!["Extended Register Read · SA 0x6 · Addr 0x1C · 4 bytes"]);
    assert_eq!(backed[1].subtitle, "SSC + 23 bits (command only) · parity OK");

    let r = run(&h, "mipi", "6 er 3 1C ", None);
    assert_eq!(r[1].guide[4].text, "DATA…");
    assert_eq!(r[1].guide[4].state, "now");
    assert_eq!(r[1].subtitle, "DATA · Read data (hex, optional) · Tab: data=");
    assert_eq!(r[0].complete, r[1].complete);

    for (q, expected) in [
        ("6 er addr=1C FFFF", "6 er 1 1C FFFF"),
        ("6 er addr=1C", "6 er 0 1C"),
        ("6 erl addr=0040", "6 erl 0 0040"),
    ] {
        let r = run(&h, "mipi", q, None);
        assert!(!r[0].copy.is_empty(), "{q}: {r:?}");
        assert_eq!(r[0].copy, run(&h, "mipi", expected, None)[0].copy, "{q}");
    }
    let r = run(&h, "mipi", "6 r 1C", None);
    let backed = run(&h, "mipi", &r[0].copy, None);
    assert_eq!(titles(&backed), vec!["Register Read · SA 0x6 · Addr 0x1C · 1 byte"]);
}

#[test]
fn mipiの値の誤り() {
    let h = mipi_host();
    let cases = [
        ("6 er addr=1C bc=3", "bc= is out of order", "Order: sa, cmd, bc, addr, data"),
        ("6 w bc=0 1C 38", "bc= is not used by Register Write", "Order: sa, cmd, addr, data"),
        ("6 w data=38", "addr is missing", "Order: sa, cmd, addr, data"),
        ("6 ew addr=40 1234", "bc is missing", "Order: sa, cmd, bc, addr, data"),
        ("6 ew 1 40 12 data=34", "data= is out of order", "Order: sa, cmd, bc, addr, data"),
        ("er 6 3 1C", "Type the SA first", "Example: mipi 6 er 3 1C FFFFFFFF"),
        ("sa=06 w 1C 38", "sa is 0 to F", "Example: mipi 6 er 3 1C FFFFFFFF"),
        ("6 er 4 1C FFFFFFFF", "BC 4 is 5 bytes, but data is 4 bytes", "BC is the byte count − 1. For 4 bytes, type 3"),
        ("6 ew 1 40 FF", "BC 1 is 2 bytes, but data is 1 byte", "BC is the byte count − 1. For 1 byte, type 0"),
        ("6 erl 8 0040", "BC is 0 to 7", "BC is the byte count − 1 (1 to 8 bytes). To leave it out, type addr= before the address"),
        ("6 ewl 7 0040 010203040506070809", "1 to 8 bytes", "Extended Register Write Long"),
        ("6 ew 10 40 12", "BC is 0 to F", "BC is the byte count − 1 (1 to 16 bytes)"),
        ("6 w 40 12", "addr is up to 1F", "Register Write"),
        ("6 w addr=XY", "addr=XY: hex only", "Register Write"),
        ("6 w0 80", "data is 7 bits (up to 7F)", "Register 0 Write"),
        ("6 w 1 1234", "1 byte only", "Register Write"),
        ("6 cmd=xx", "cmd=xx: unknown command", "Commands: w0 w r ew er ewl erl"),
    ];
    for (q, title, subtitle) in cases {
        let r = run(&h, "mipi", q, None);
        assert_eq!(r.len(), 1, "{q}: {r:?}");
        assert_eq!((&*r[0].title, &*r[0].subtitle), (title, subtitle), "{q}");
        assert!(r[0].bad && r[0].copy.is_empty());
    }
}

#[test]
fn mipiの入力案内と種類の一覧() {
    let h = mipi_host();
    let fills = |q: &str| run(&h, "mipi", q, None).into_iter().filter_map(|r| r.fill).collect::<Vec<_>>();
    assert_eq!(fills("6 "), vec!["mipi 6 w0 ", "mipi 6 w ", "mipi 6 r ", "mipi 6 ew ", "mipi 6 er ", "mipi 6 ewl ", "mipi 6 erl "]);
    assert_eq!(fills("6 e"), vec!["mipi 6 ew ", "mipi 6 er ", "mipi 6 ewl ", "mipi 6 erl "]);
    for (q, expected) in [("6 er", vec!["er", "erl"]), ("6 w", vec!["w0", "w"]), ("6 ew", vec!["ew", "ewl"]), ("6 cmd=er", vec!["er", "erl"])] {
        let r = run(&h, "mipi", q, None);
        assert_eq!(r.iter().map(|row| row.title.as_str()).collect::<Vec<_>>(), expected, "{q}");
    }
    let r = run(&h, "mipi", "sa=0x6  cmd=e", None);
    assert_eq!(r[1].title, "er");
    assert_eq!(r[1].fill.as_deref(), Some("mipi sa=0x6  cmd=er "));
    assert_eq!(r[1].subtitle, "Extended Register Read · [bc] addr data…");
    assert_eq!(fills("sa=6 ")[0], "mipi sa=6 w0 ");

    for (q, bit) in [("1", "1"), ("1 ", "1"), ("0", "0")] {
        let r = run(&h, "mipi", q, None);
        assert_eq!(r.len(), 8);
        assert_eq!(r[0].fill.as_deref(), Some(format!("mipi {bit} w0 ").as_str()));
        assert_eq!(band(&r), format!("SSC:{bit}"));
        assert_eq!(r[7].band[0].bad, bit == "0");
    }

    let r = run(&h, "mipi", "", None);
    assert_eq!(r[0].title, "SA CMD …");
    assert_eq!(r[0].subtitle, "SA · Slave address (hex, 0 to F). Or type bits from the SSC 10 · Tab: sa=");
    assert_eq!(r[0].complete.as_deref(), Some("mipi sa="));
    let r = run(&h, "mipi", "6", None);
    assert_eq!(r[0].title, "SA CMD …");
    assert_eq!(r[0].guide[0].state, "now");
    assert_eq!(r[0].complete.as_deref(), Some("mipi 6 cmd="));
    assert!(r[0].subtitle.ends_with(" · Tab: cmd="));

    let r = run(&h, "mipi", "6 er ", None);
    assert_eq!(r[0].title, "er SA [BC] ADDR DATA…");
    assert_eq!(r[0].guide.iter().map(|s| s.state.as_str()).collect::<Vec<_>>(), ["", "done", "now", "", ""]);
    assert_eq!(r[0].subtitle, "BC · Byte count − 1 (hex, 0 to F) · Tab: bc=");
    assert_eq!(r[0].complete.as_deref(), Some("mipi 6 er bc="));
    let r = run(&h, "mipi", "6 er 3", None);
    assert_eq!((&*r[0].guide[2].text, &*r[0].guide[2].state), ("[BC]", "now"));
    assert_eq!(r[0].complete.as_deref(), Some("mipi 6 er 3 addr="));
    let r = run(&h, "mipi", "6 er bc=", None);
    assert_eq!(r[0].guide[2].state, "now");
    assert!(r[0].complete.is_none());
    assert_eq!(r[0].subtitle, "BC · Byte count − 1 (hex, 0 to F)");
    let r = run(&h, "mipi", "6 ew 1 40", None);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].title, "ew SA BC ADDR DATA…");
    assert!(!r[0].bad && r[0].copy.is_empty());
    assert_eq!(r[0].guide[3].state, "now");
    assert_eq!(r[0].subtitle, "ADDR · Register address (hex, 00 to FF) · Tab: data=");
}

#[test]
fn mipiのクリップボードのビット列() {
    let h = mipi_host();
    let r = run(&h, "mipi", "", Some("10 0110_0101 1100\r\n1001 1100 000"));
    assert_eq!(r[0].band[0].bits, "10");
    assert_eq!(r[1].subtitle, "From the clipboard · SSC + 23 bits · parity OK");
    assert_eq!(copies(&r[1])[1].1, "1001100101110010011100000");
    let r = run(&h, "mipi", "", Some("01 0110 0101 1100 1001 1100 000"));
    assert_eq!(r[2].title, "The SSC must be 10");
    assert!(r[2].bad);
    let r = run(&h, "mipi", "", Some("10011001011100"));
    assert_eq!(r[0].title, "SA CMD …");
}

#[test]
fn mipiのデータの列だけを読む() {
    // 表のデータの列だけを写したもの. 1ビットがSCLKの1と0の2行に並ぶ
    let h = mipi_host();
    let bits = "1001100000000011011010010000000010";
    let col: String = bits.chars().flat_map(|c| [c, c]).map(|c| format!("{c}\r\n")).collect();
    let summary = "Extended Register Write · SA 0x6 · Addr 0xB4 · Data 0x00";
    let r = run(&h, "mipi", "", Some(&col));
    assert_eq!(r[1].title, summary, "{:?}", r);
    assert_eq!(r[1].subtitle, "From the clipboard · 2 rows per bit · SSC + 32 bits · parity OK");
    assert_eq!(copies(&r[1])[1].1, bits);
    // 前の何も送っていない行, 最後のBの1行がない, 後ろの0の行
    let col2 = format!("0\n0\n{}0\n0\n", &col[..col.len() - 3]);
    let r = run(&h, "mipi", "", Some(&col2));
    assert_eq!(r[1].title, summary, "{:?}", r);
    // 打っても読む
    let typed: String = bits.chars().flat_map(|c| [c, c, ' ']).collect();
    let r = run(&h, "mipi", &typed, None);
    assert_eq!(r[1].title, summary, "{:?}", r);
    assert_eq!(r[1].subtitle, "2 rows per bit · SSC + 32 bits · parity OK");
    // そろっていないものは今までどおり誤り
    let r = run(&h, "mipi", "1100 0011", None);
    assert!(r.iter().any(|x| x.title == "The SSC must be 10"), "{:?}", r);
}

#[test]
fn mipiの設定のコマンド() {
    let h = mipi_host();
    let r = run(&h, "mipi", "6 mw 40 F0 05", None);
    assert_eq!(r[0].title, "Masked Write is not set up");
    assert!(r[0].bad);
    let mut options = Options::new();
    options.entry("mipi".into()).or_default().insert("masked_write".into(), "0001 0101".into());
    h.set_options(options);
    assert_eq!(run(&h, "mipi", "6 ", None)[7].fill.as_deref(), Some("mipi 6 mw "));
    let r = run(&h, "mipi", "6 mw 40 F0 05", None);
    assert_eq!(band(&r), "SSC:10 | SA:0110 CMD:00010101 P:0 | ADDRESS:01000000 P:0 | MASK:11110000 P:1 | DATA:00000101 P:1 | B:0");
    assert_eq!(copies(&r[0])[3], ("Copy mask  0xF0", "0xF0"));
    let back = run(&h, "mipi", &r[0].copy, None);
    assert_eq!(titles(&back), vec!["Masked Write · SA 0x6 · Addr 0x40 · Mask 0xF0 · Data 0x05"]);
    assert_eq!(copies(&back[1])[4], ("Copy mask  0xF0", "0xF0"));
}

fn frame_rows(byte: u8) -> Vec<u8> {
    // SA 6, Register Write, 0x1C, データ
    let mut bits = String::from("0110010111001");
    bits += &format!("{:08b}", byte);
    bits.push(if byte.count_ones() % 2 == 0 { '1' } else { '0' });
    bits.chars().map(|c| c as u8 - b'0').collect()
}

#[test]
fn mipiの表を読む() {
    let h = mipi_host();
    let a = frame_rows(0x38);
    let b = frame_rows(0x80);
    let mut t = String::from("Label\tSCLK\tACTIVE\tLOW_POW\tEmpty\n");
    for d in [1, 1, 0, 0] {
        t += &format!("x\t0\t{}\t{}\t0\n", d, d);
    }
    for i in 0..a.len() {
        t += &format!("x\t1\t{}\t{}\t0\n", a[i], b[i]);
        t += &format!("x\t0\t{}\t{}\t0\n", a[i], b[i]);
    }
    for _ in 0..2 {
        t += "x\t0\t0\t0\t0\n";
    }
    let rows = run(&h, "mipi", "", Some(&t));
    assert_eq!(rows.len(), 3, "{:?}", rows);
    assert_eq!(rows[0].title, "ACTIVE");
    let summary = "Register Write · SA 0x6 · Addr 0x1C · Data 0x38";
    assert_eq!(rows[0].subtitle, format!("{summary} · parity OK"));
    assert_eq!(rows[0].copy, "1001100101110010011100000");
    assert_eq!(copies(&rows[0]), vec![
        ("Copy bits  1001100101110010011100000", "1001100101110010011100000"),
        ("Copy  Register Write · SA 0x6 · Addr 0x1C · Data 0x38", summary),
    ]);
    assert_eq!(rows[1].title, "LOW_POW");
    assert_eq!(rows[1].subtitle, "Register Write · SA 0x6 · Addr 0x1C · Data 0x80 · parity OK");
    assert_eq!(rows[2].title, "Empty");
    assert_eq!(rows[2].subtitle, "No command");
    // 見出しだけ大文字小文字が違っても読む. SSCがない列, ビットが足りない列
    let t2 = "sclk\tA\tB\n0\t1\t0\n1\t1\t0\n0\t1\t0\n1\t1\t0\n";
    let rows = run(&h, "mipi", "", Some(t2));
    assert!(rows[0].subtitle.contains("SSC not found"), "{:?}", rows);
    assert_eq!(rows[1].subtitle, "No command");
    let t3 = "SCLK\tA\n0\t1\n0\t0\n1\t0\n0\t0\n1\t1\n0\t1\n";
    let rows = run(&h, "mipi", "", Some(t3));
    assert!(rows[0].subtitle.contains("more bits for the command frame"), "{:?}", rows);
    // 表でないクリップボードは使い方
    let rows = run(&h, "mipi", "", Some("hello"));
    assert_eq!(rows[0].title, "SA CMD …");
}

#[test]
fn 例外はエラーの行() {
    let d = tmpdir("throw");
    fs::write(d.join("a.js"), r#"export const meta={title:"Bad",keyword:"bad"};
export function search(q,c){ if(q==="arr") return "str"; if(q==="ok") return [{title:"t"}]; throw new Error("boom\nsecond"); }"#).unwrap();
    let h = ExtHost::start(vec![d]);
    let r = run(&h, "bad", "x", None);
    assert_eq!(r.len(), 1);
    assert_eq!(r[0].title, "Bad: boom");
    let r = run(&h, "bad", "arr", None);
    assert!(r[0].title.starts_with("Bad: "), "{}", r[0].title);
    let r = run(&h, "bad", "ok", None);
    assert_eq!(r[0], ExtRow {
        title: "t".into(), subtitle: "".into(), copy: "t".into(), url: None, fill: None,
        complete: None, band: vec![], bad: false, copies: vec![], hint: None, guide: vec![],
    });
    assert!(run(&h, "none", "x", None).is_empty());
}

#[test]
fn 行は50件まで() {
    let d = tmpdir("many");
    fs::write(d.join("m.js"), r#"export const meta={keyword:"m"};
export function search(q){ return Array.from({length:80},(_, i)=>({title:"r"+i, url:"https://example.com/"+i})); }"#).unwrap();
    let h = ExtHost::start(vec![d]);
    let r = run(&h, "m", "", None);
    assert_eq!(r.len(), 50);
    assert_eq!(r[1].url.as_deref(), Some("https://example.com/1"));
}

#[test]
fn 行ごとのコピー項目とキーの説明と入力案内を読む() {
    let d = tmpdir("row-guide");
    fs::write(d.join("g.js"), r#"
export const meta = { keyword: "g" };
export function search() {
  return [
    {
      title: "Frame", copy: "default", hint: "Copy frame",
      copies: [
        { label: "", copy: "invalid" }, { label: "Invalid", copy: "" },
        ...Array.from({ length: 17 }, (_, i) => ({ label: `Copy ${i}`, copy: `${i}` })),
      ],
      guide: [
        { text: "er", state: "" }, { text: "SA", state: "done" },
        { text: "[BC]", state: "now" }, { text: "ADDR", state: "other" },
        ...Array.from({ length: 13 }, (_, i) => ({ text: `DATA${i}` })),
      ],
    },
    { title: "Empty hint", hint: "" },
  ];
}
"#).unwrap();
    let h = ExtHost::start(vec![d]);
    let rows = run(&h, "g", "", None);
    let r = &rows[0];
    assert_eq!(r.copy, "default");
    assert_eq!(r.copies, (0..16).map(|i| ExtCopy { label: format!("Copy {i}"), text: i.to_string() }).collect::<Vec<_>>());
    assert_eq!(r.hint.as_deref(), Some("Copy frame"));
    assert_eq!(r.guide.len(), 16);
    assert_eq!(r.guide[..4], [("er", ""), ("SA", "done"), ("[BC]", "now"), ("ADDR", "")]
        .map(|(text, state)| GuidePart { text: text.into(), state: state.into() }));
    assert_eq!(r.guide[15], GuidePart { text: "DATA11".into(), state: "".into() });
    assert_eq!(rows[1].hint, None);
}

#[test]
fn 無限ループは止まって次が動く() {
    let d = tmpdir("loop");
    fs::write(d.join("l.js"), r#"export const meta={title:"Loop",keyword:"l"};
export function search(q){ if(q==="loop"){ while(true){} } return [{title:"fine "+q}]; }"#).unwrap();
    let h = ExtHost::start(vec![d]);
    let t = Instant::now();
    let r = run(&h, "l", "loop", None);
    let el = t.elapsed();
    assert!(r[0].title.starts_with("Loop: 時間切れ"), "{}", r[0].title);
    assert!(el >= Duration::from_millis(150) && el < Duration::from_millis(1000), "{:?}", el);
    let r = run(&h, "l", "next", None);
    assert_eq!(r[0].title, "fine next");
}

#[test]
fn メモリの使いすぎも止まる() {
    let d = tmpdir("mem");
    fs::write(d.join("m.js"), r#"export const meta={title:"Mem",keyword:"m"};
export function search(q){ if(q==="big"){ const a=[]; for(;;) a.push("x".repeat(1000000)+a.length); } return [{title:"ok"}]; }"#).unwrap();
    let h = ExtHost::start(vec![d]);
    let r = run(&h, "m", "big", None);
    assert!(r[0].title.starts_with("Mem: "), "{}", r[0].title);
    let r = run(&h, "m", "x", None);
    assert_eq!(r[0].title, "ok");
}

#[test]
fn metaのないファイルなどはエラー() {
    let d = tmpdir("nometa");
    fs::write(d.join("nometa.js"), "export function search(q){return []}").unwrap();
    fs::write(d.join("nosearch.js"), "export const meta={keyword:'a'};").unwrap();
    fs::write(d.join("syntax.js"), "export const meta = {").unwrap();
    fs::write(d.join("nokw.js"), "export const meta={}; export function search(){return []}").unwrap();
    fs::write(d.join("spin.js"), "export const meta={keyword:'s'}; while(true){}").unwrap();
    fs::write(d.join("good.js"), "export const meta={keyword:'g'}; export function search(){return []}").unwrap();
    let h = ExtHost::start(vec![d]);
    let errs = h.errors();
    let names: Vec<&str> = errs.iter().map(|e| e.0.as_str()).collect();
    assert_eq!(names, vec!["nokw", "nometa", "nosearch", "spin", "syntax"], "{:?}", errs);
    assert!(errs[1].1.contains("meta"), "{:?}", errs);
    assert!(errs[3].1.contains("時間切れ"), "{:?}", errs);
    assert_eq!(h.list().len(), 1);
}

#[test]
fn reloadで変更が反映される() {
    let d = tmpdir("reload");
    let p = d.join("r.js");
    fs::write(&p, r#"export const meta={title:"R",keyword:"r"}; export function search(q){return [{title:"v1"}]}"#).unwrap();
    let h = ExtHost::start(vec![d.clone()]);
    assert_eq!(run(&h, "r", "", None)[0].title, "v1");
    // 変えていなければ読み直さない(ここでは動作だけ確かめる)
    h.reload_wait();
    assert_eq!(run(&h, "r", "", None)[0].title, "v1");
    // 内容(長さ)を変える
    fs::write(&p, r#"export const meta={title:"R2",keyword:"r2"}; export function search(q){return [{title:"version two"}]}"#).unwrap();
    h.reload_wait();
    assert_eq!(h.list()[0].keyword, "r2");
    assert_eq!(run(&h, "r2", "", None)[0].title, "version two");
    assert!(run(&h, "r", "", None).is_empty());
    // 新しいファイル, 壊す, 消す
    fs::write(d.join("n.js"), "export const meta={keyword:'n'}; export function search(){return [{title:'new'}]}").unwrap();
    h.reload_wait();
    assert_eq!(h.list().len(), 2);
    fs::write(&p, "export const meta = {").unwrap();
    h.reload_wait();
    assert_eq!(h.list().len(), 1);
    assert_eq!(h.errors().len(), 1);
    fs::remove_file(&p).unwrap();
    h.reload_wait();
    assert!(h.errors().is_empty());
    assert_eq!(h.list().len(), 1);
}

#[test]
fn クリップボードはmetaで頼んだときだけ渡る() {
    let d = tmpdir("clip");
    fs::write(d.join("a.js"), "export const meta={keyword:'a',clipboard:true}; export function search(q,c){return [{title:'['+c.clipboard+']'}]}").unwrap();
    fs::write(d.join("b.js"), "export const meta={keyword:'b'}; export function search(q,c){return [{title:'['+c.clipboard+']'}]}").unwrap();
    let h = ExtHost::start(vec![d]);
    assert_eq!(run(&h, "a", "", Some("abc"))[0].title, "[abc]");
    assert_eq!(run(&h, "a", "", None)[0].title, "[]");
    assert_eq!(run(&h, "b", "", Some("abc"))[0].title, "[]");
}

#[test]
fn 溜まった古い要求は捨てて最新だけ実行する() {
    let d = tmpdir("gen");
    fs::write(d.join("s.js"), "export const meta={keyword:'s'}; export function search(q){ const t=Date.now(); while(Date.now()-t<60){} return [{title:q}]}").unwrap();
    let h = ExtHost::start(vec![d]);
    let rxs: Vec<_> = (1..=10u64).map(|g| (g, h.search("s", &format!("q{}", g), None, 1000 + g))).collect();
    let mut got = Vec::new();
    for (g, rx) in rxs {
        if let Ok(r) = rx.recv() {
            assert_eq!(r.generation, 1000 + g);
            got.push(r.rows[0].title.clone());
        }
    }
    assert_eq!(got.last().unwrap(), "q10");
    assert!(got.len() < 10, "{:?}", got);
}

#[test]
fn コマンドフレームのパリティはsaを含む() {
    let h = mipi_host();
    // SAの1の数が偶数(6)と奇数(7)で, コマンドフレームのPが変わる
    for (sa, p) in [("6", "1"), ("7", "0")] {
        let r = run(&h, "mipi", &format!("{sa} w 1C 38"), None);
        assert_eq!(r[0].band[4].bits, p);
        assert!(run(&h, "mipi", &r[0].copy, None).iter().all(|x| !x.bad));
    }
}

#[test]
fn 同じファイル名は先のフォルダーを使う() {
    let a = tmpdir("prio-a");
    let b = tmpdir("prio-b");
    let missing = b.join("none");
    fs::write(a.join("x.js"), r#"export const meta={keyword:"x"};
export function search(){ return [{title:"user"}]; }"#).unwrap();
    fs::write(b.join("x.js"), r#"export const meta={keyword:"x"};
export function search(){ return [{title:"bundled"}]; }"#).unwrap();
    fs::write(b.join("y.js"), r#"export const meta={keyword:"y"};
export function search(){ return [{title:"only-b"}]; }"#).unwrap();
    // 先のフォルダーが優先. 存在しないフォルダーがあっても動く
    let h = ExtHost::start(vec![missing.clone(), a.clone(), b.clone()]);
    assert_eq!(h.list().len(), 2);
    assert_eq!(run(&h, "x", "", None)[0].title, "user");
    assert_eq!(run(&h, "y", "", None)[0].title, "only-b");
    // 順番を逆にすると同梱の方
    let h = ExtHost::start(vec![b, a]);
    assert_eq!(run(&h, "x", "", None)[0].title, "bundled");
}

#[test]
fn 計算のモードで使えるかはmetaで決まる() {
    let d = tmpdir("calcmeta");
    fs::write(d.join("a.js"), "export const meta={keyword:'a',calc:true}; export function search(){return []}").unwrap();
    fs::write(d.join("b.js"), "export const meta={keyword:'b'}; export function search(){return []}").unwrap();
    fs::write(d.join("mipi.js"), include_str!("../../../extensions/mipi.js")).unwrap();
    let h = ExtHost::start(vec![d]);
    let v: Vec<(String, bool)> = h.list().into_iter().map(|m| (m.keyword, m.calc)).collect();
    assert_eq!(v, vec![("a".into(), true), ("b".into(), false), ("mipi".into(), true)]);
}
