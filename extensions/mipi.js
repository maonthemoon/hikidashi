// MIPI RFFEのコマンドを読み解く拡張. 計算のモード(`= `)の中でも, ふだんの検索でも使える.
//   mipi 10 0110 010 11100 1 00111000 0 0  SSCから最後のBまでのビット列を読み解く
//   mipi 6 w 1C 38                        SA, 種類, アドレス, データを指定してビット列を作る
//   mipi 6 er 3 1C FFFFFFFF               BCはバイト数−1. 名前付きの欄(addr=1Cなど)も使える
//   mipi                                  クリップボードのビット列か表(SCLKの列とデータの列. データの列だけでもよい)を読む
// Masked Writeはconfig.tomlの[ext.mipi] masked_write にコマンドの8ビットを書いたときだけ使える.
export const meta = { title: "MIPI RFFE", keyword: "mipi", clipboard: true, calc: true };

const SSC = "10";
const CMDS = [
  { key: "w0", title: "Register 0 Write", fields: ["data"] },
  { key: "w", title: "Register Write", fields: ["addr", "data"], addr: "1F" },
  { key: "r", title: "Register Read", fields: ["addr", "data"], addr: "1F", read: true },
  { key: "ew", title: "Extended Register Write", fields: ["bc", "addr", "data"], addr: "FF", bc: 0xf },
  { key: "er", title: "Extended Register Read", fields: ["bc", "addr", "data"], addr: "FF", bc: 0xf, read: true },
  { key: "ewl", title: "Extended Register Write Long", fields: ["bc", "addr", "data"], addr: "FFFF", bc: 7 },
  { key: "erl", title: "Extended Register Read Long", fields: ["bc", "addr", "data"], addr: "FFFF", bc: 7, read: true },
  { key: "mw", title: "Masked Write", fields: ["addr", "mask", "data"], addr: "FF" },
];
const EXAMPLE = "Example: mipi 6 er 3 1C FFFFFFFF";
const SA_HELP = "SA · Slave address (hex, 0 to F). Or type bits from the SSC 10";
const SSC_HELP = "Type the bits from the SSC 10";

const bin = (n, w) => n.toString(2).padStart(w, "0");
const upperHex = (n) => n.toString(16).toUpperCase();
const hex = (n, w = 1) => "0x" + upperHex(n).padStart(w, "0");
const ones = (s) => s.split("").filter((c) => c === "1").length;
// コマンドフレームはSAも含めた13ビットで奇数パリティを取る.
const parityOf = (s) => (ones(s) % 2 === 0 ? "1" : "0");
const count = (n, word) => `${n} ${word}${n === 1 ? "" : "s"}`;
const lengthText = (n) => `SSC + ${count(n, "bit")}`;
const seg = (label, bits, kind) => ({ label, bits, kind });
const onlyBits = (s) => /^[01_\s]+$/.test(s) && /[01]/.test(s);
const clean = (s) => s.replace(/[\s_]/g, "");

function maskCmd(ctx) {
  const bits = clean(String((ctx.options || {}).masked_write || ""));
  return /^[01]{8}$/.test(bits) ? bits : "";
}

// コマンドフレームの8ビットから, 種類とこのあとの並びを決める
function plan(body, mask) {
  if (mask && body === mask) return { key: "mw", segs: [seg("CMD", body, "cmd")], frames: ["addr", "mask", "data", "B"] };
  if (body[0] === "1") return { key: "w0", segs: [seg("CMD", "1", "cmd"), seg("DATA", body.slice(1), "data")], frames: ["B"], data7: parseInt(body.slice(1), 2) };
  if (body.startsWith("010") || body.startsWith("011")) {
    const read = body[2] === "1";
    const p = { key: read ? "r" : "w", segs: [seg("CMD", body.slice(0, 3), "cmd"), seg("ADDR", body.slice(3), "addr")], addr: parseInt(body.slice(3), 2) };
    p.frames = read ? ["B", "data", "B"] : ["data", "B"];
    return p;
  }
  const ext = body.startsWith("0000") || body.startsWith("0010");
  const long = body.startsWith("00110") || body.startsWith("00111");
  if (!ext && !long) return null;
  const cut = ext ? 4 : 5;
  const read = ext ? body[2] === "1" : body[4] === "1";
  const n = parseInt(body.slice(cut), 2) + 1;
  const data = new Array(n).fill("data");
  const addr = ext ? ["addr"] : ["addr", "addr"];
  return {
    key: (read ? "er" : "ew") + (long ? "l" : ""),
    segs: [seg("CMD", body.slice(0, cut), "cmd"), seg("BC", body.slice(cut), "bc")],
    bytes: n,
    long,
    frames: read ? [...addr, "B", ...data, "B"] : [...addr, ...data, "B"],
  };
}

const LABELS = { addr: "ADDRESS", mask: "MASK", data: "DATA" };
const FRAME_NAMES = { cmd: "Command frame", addr: "Address frame", mask: "Mask frame", data: "Data frame" };

// SSCのあとのビットをフレームに分ける. 打ちかけのフレームも帯に残す.
function decode(sequence, mask) {
  const bits = sequence.slice(2);
  const ssc = sequence.slice(0, 2);
  const sscBad = !SSC.startsWith(ssc);
  const frames = [];
  const errors = sscBad ? [{ title: "The SSC must be 10", sub: SSC_HELP }] : [];
  const r = { ssc, sscBad, frames, errors, data: [], length: bits.length };
  if (bits.length < 13) {
    frames.push({
      kind: "cmd",
      segs: [
        seg("SA", bits.slice(0, 4), "sa"),
        seg("CMD", bits.slice(4, 12), "cmd"),
        seg("P", bits.slice(12), "p"),
      ].filter((s) => s.bits),
    });
    r.next = bits.length < 4 ? "SA" : bits.length < 12 ? "command" : "P";
    return r;
  }

  const frame = (kind, segs, s, number = "") => {
    const want = parityOf(s.slice(0, -1));
    const p = s.slice(-1);
    frames.push({ kind, segs: [...segs, seg("P", p, "p")], bits: s, bad: p !== want, want, number });
  };
  const sab = bits.slice(0, 4);
  const body = bits.slice(4, 12);
  const pl = plan(body, mask);
  r.sa = hex(parseInt(sab, 2));
  const command = pl ? pl.segs : [seg("CMD", body, "cmd")];
  frame("cmd", [seg("SA", sab, "sa"), ...command], bits.slice(0, 13));
  if (!pl) {
    errors.push({ title: "Unknown command", sub: `Command bits ${body}` });
    return r;
  }

  r.cmd = CMDS.find((c) => c.key === pl.key);
  r.bytes = pl.bytes || 1;
  if (pl.data7 !== undefined) r.data.push(pl.data7);
  if (pl.addr !== undefined) r.addr = pl.addr;

  const frameLength = (n, f) => n + (f === "B" ? 1 : 9);
  const total = 13 + pl.frames.reduce(frameLength, 0);
  const half = 13 + pl.frames.slice(0, pl.frames.indexOf("B") + 1).reduce(frameLength, 0);
  r.total = total;
  r.commandOnly = half < total && bits.length === half;
  let addrBits = "";
  let pos = 13;
  for (const f of pl.frames) {
    const n = f === "B" ? 1 : 9;
    const s = bits.slice(pos, pos + n);
    if (s.length < n) {
      if (s) frames.push({ kind: f, segs: [seg(LABELS[f], s, f)] });
      break;
    }
    pos += n;
    if (f === "B") {
      frames.push({ kind: "b", segs: [seg("B", s, "b")], bad: s !== "0" });
      if (s !== "0") errors.push({ title: "B must be 0", sub: "The bus park cycle is 0" });
      continue;
    }
    const field = s.slice(0, 8);
    const v = parseInt(field, 2);
    let number = "";
    if (f === "addr") {
      if (pl.long) number = ` ${1 + addrBits.length / 8}`;
      addrBits += field;
    } else if (f === "mask") r.mask = v;
    else {
      if (r.bytes > 1) number = ` ${r.data.length + 1}`;
      r.data.push(v);
    }
    frame(f, [seg(LABELS[f], field, f)], s, number);
  }
  if (addrBits && (!pl.long || addrBits.length === 16)) r.addr = parseInt(addrBits, 2);

  if (!r.commandOnly && bits.length !== total) {
    const diff = total - bits.length;
    const title = diff > 0
      ? count(diff, "more bit") + (diff === 1 ? " (the last B)" : "")
      : count(-diff, "extra bit");
    const sub = `${r.cmd.title} is ${lengthText(total)}. SSC + ${bits.length} typed`;
    errors.push({ title, sub: sub + (sscBad ? ` · ${SSC_HELP}` : ""), length: true });
  }
  return r;
}

const addrText = (r) => hex(r.addr, r.cmd.addr.length === 4 ? 4 : 2);
const dataText = (r) => r.data.map((v) => hex(v, 2)).join(" ");
const errorRow = (title, subtitle) => ({ title, subtitle, copy: "", bad: true });
const copyItem = (label, copy) => ({ label, copy });

function describe(r) {
  let title = `${r.cmd.title} · SA ${r.sa}`;
  if (r.addr !== undefined) title += ` · Addr ${addrText(r)}`;
  if (r.mask !== undefined) title += ` · Mask ${hex(r.mask, 2)}`;
  if (r.data.length) title += ` · ${r.cmd.read ? "Read data" : "Data"} ${dataText(r)}`;
  else if (r.commandOnly) title += ` · ${count(r.bytes, "byte")}`;
  return title;
}

function parityErrors(r) {
  return r.frames
    .filter((f) => f.bad && f.want !== undefined)
    .map((f) => `${FRAME_NAMES[f.kind]}${f.number}: P should be ${f.want}`);
}

function bitCopies(r, bits) {
  const copies = [copyItem(`Copy bits  ${bits}`, bits), copyItem("Copy command frame", r.frames[0].bits)];
  if (r.addr !== undefined) {
    const address = addrText(r);
    copies.push(copyItem(`Copy address  ${address}`, address));
  }
  if (r.mask !== undefined) {
    const mask = hex(r.mask, 2);
    copies.push(copyItem(`Copy mask  ${mask}`, mask));
  }
  if (r.data.length) {
    const data = dataText(r);
    copies.push(copyItem(`Copy data  ${data}`, data));
  }
  return copies;
}

// 初めの行はSSC, コマンド, アドレスなどとデータ3つまで. 次の行からはデータ6つずつ.
function bandRows(r, fields = { copy: "" }) {
  const rows = [];
  let band = [{ ...seg("SSC", r.ssc, "ssc"), bad: r.sscBad }];
  const add = () => rows.push({ title: band.map((s) => s.bits).join(" "), subtitle: "", ...fields, band });
  let data = 0;
  let max = 3;
  for (const f of r.frames) {
    if (f.kind === "data") {
      if (data === max) {
        add();
        band = [];
        data = 0;
        max = 6;
      }
      data++;
    }
    f.segs.forEach((s, i) => band.push({ ...s, gap: i === 0, bad: f.bad }));
  }
  add();
  return rows;
}

function breakdown(bits, mask, from = "") {
  const r = decode(bits, mask);
  const errors = r.errors.map((e) => errorRow(e.title, e.sub));
  if (r.next) {
    const left = 13 - r.length;
    const subtitle = `${count(left, "more bit")} for the command frame (SA 4, command 8, parity 1)`;
    return [...bandRows(r), { title: `Next: ${r.next}`, subtitle, copy: "" }, ...errors];
  }
  if (!r.cmd) return [...bandRows(r), ...errors];

  const title = describe(r);
  const parity = parityErrors(r);
  const copies = [copyItem(`Copy  ${title}`, title), ...bitCopies(r, SSC + bits.slice(2))];
  const summary = {
    title,
    subtitle: [
      from,
      lengthText(r.commandOnly ? r.length : r.total) + (r.commandOnly ? " (command only)" : ""),
      parity.length ? "parity NG" : "parity OK",
      ...parity,
    ].filter(Boolean).join(" · "),
    copy: title,
    copies,
  };
  return [...bandRows(r, { copy: title, copies }), summary, ...errors];
}

// 入力を検査してから, 各フレームに奇数パリティを付けて連結する.
function encode(c, v, mask) {
  const out = [SSC];
  const put = (b) => out.push(b + parityOf(b));
  const sa = bin(v.sa, 4);
  const data = v.data || [];
  if (c.key === "w0") {
    put(sa + "1" + bin(data[0], 7));
    return out.join("") + "0";
  }
  if (c.key === "w" || c.key === "r") {
    put(sa + (c.read ? "011" : "010") + bin(v.addr, 5));
  } else if (c.bc === 0xf) {
    put(sa + (c.read ? "0010" : "0000") + bin(v.bc, 4));
    put(bin(v.addr, 8));
  } else if (c.bc === 7) {
    put(sa + (c.read ? "00111" : "00110") + bin(v.bc, 3));
    put(bin(v.addr >> 8, 8));
    put(bin(v.addr & 0xff, 8));
  } else {
    put(sa + mask);
    put(bin(v.addr, 8));
    put(bin(v.mask, 8));
  }
  if (c.read) {
    out.push("0");
    if (!data.length) return out.join("");
  }
  data.forEach((b) => put(bin(b, 8)));
  return out.join("") + "0";
}

function fieldLabel(c, field) {
  if (field === "bc" && c.read) return "[BC]";
  if (field === "data" && c.bc !== undefined) return "DATA…";
  return field.toUpperCase();
}

function fieldHelp(c, field) {
  const maxBytes = c.bc + 1;
  if (field === "bc") return `BC · Byte count − 1 (hex, 0 to ${upperHex(c.bc)})`;
  if (field === "addr") return `ADDR · Register address (hex, ${"0".repeat(c.addr.length)} to ${c.addr})`;
  if (field === "mask") return "MASK · Mask (hex, 00 to FF). Bits that are 0 are written";
  if (c.read) return "DATA · Read data (hex, optional)";
  const range = c.bc !== undefined ? `1 to ${maxBytes} bytes` : c.key === "w0" ? "00 to 7F" : "00 to FF";
  return `DATA · Write data (hex, ${range})`;
}

function guideRow(guide, subtitle, complete, tab) {
  return {
    title: guide.map((g) => g.text).join(" "),
    guide,
    subtitle: subtitle + (tab ? ` · Tab: ${tab}=` : ""),
    complete,
    copy: "",
  };
}

function saGuide(input, named, hasValue) {
  const tab = named && !hasValue ? "" : hasValue ? "cmd" : "sa";
  const guide = [{ text: "SA", state: "now" }, { text: "CMD", state: "" }, { text: "…", state: "" }];
  const complete = tab ? input + (hasValue ? " " : "") + tab + "=" : undefined;
  return guideRow(guide, SA_HELP, complete, tab);
}

function availableCommands(mask) {
  return CMDS.filter((c) => c.key !== "mw" || mask);
}

function cmdRows(commands, prefix, named) {
  return commands.map((c) => ({
    title: c.key,
    subtitle: `${c.title} · ${c.fields.map((f) => fieldLabel(c, f).toLowerCase()).join(" ")}`,
    fill: `${prefix}${named ? "cmd=" : ""}${c.key} `,
    copy: "",
  }));
}

function token(word) {
  const m = /^([a-z]+)=(.*)$/i.exec(word);
  return { word, name: m ? m[1].toLowerCase() : "", value: m ? m[2] : word };
}

function readHex(value) {
  return /^(?:0x)?[0-9a-f]+$/i.test(value) ? value.replace(/^0x/i, "") : "";
}

function dataBytes(value) {
  const parts = value.split(",").filter(Boolean).map(readHex);
  if (!parts.length || parts.some((part) => !part)) return null;
  const data = [];
  for (let part of parts) {
    if (part.length % 2) part = "0" + part;
    for (let i = 0; i < part.length; i += 2) data.push(parseInt(part.slice(i, i + 2), 16));
  }
  return data;
}

const optional = (c, field) => c.read && (field === "bc" || field === "data");

// 名前付きの欄も信号の並びに従って読む. データ欄では続けて値を打てる.
function parseFields(c, args, sa) {
  const v = { sa };
  const fields = c.fields;
  const order = `Order: sa, cmd, ${fields.join(", ")}`;
  const invalid = (title, subtitle = order) => ({ error: errorRow(title, subtitle) });
  let next = 0;
  let last = -1;
  let pending = false;
  for (const arg of args) {
    const at = arg.name ? fields.indexOf(arg.name) : next;
    if (at < 0) {
      if (arg.name === "sa" || arg.name === "cmd") return invalid(`${arg.name}= is out of order`);
      return invalid(`${arg.name}= is not used by ${c.title}`);
    }
    if (arg.name && (at < next || at === last)) return invalid(`${arg.name}= is out of order`);
    if (pending) return invalid(`${fields[last]} is missing`);
    const skipped = fields.slice(next, at).find((f) => !optional(c, f));
    if (skipped) return invalid(`${skipped} is missing`);
    last = at;
    if (!arg.value) {
      pending = true;
      continue;
    }
    const field = fields[at];
    if (field === "data") {
      const bytes = dataBytes(arg.value);
      if (!bytes) return invalid(`${arg.word}: hex only`, c.title);
      v.data = (v.data || []).concat(bytes);
      next = at;
      continue;
    }
    const digits = readHex(arg.value);
    if (!digits) return invalid(`${arg.word}: hex only`, c.title);
    const n = parseInt(digits, 16);
    if (field === "bc" && n > c.bc) {
      const sub = `BC is the byte count − 1 (1 to ${c.bc + 1} bytes)`;
      const note = c.read ? ". To leave it out, type addr= before the address" : "";
      return invalid(`BC is 0 to ${upperHex(c.bc)}`, sub + note);
    }
    if (field === "addr" && n > parseInt(c.addr, 16)) return invalid(`addr is up to ${c.addr}`, c.title);
    if (field === "mask" && n > 0xff) return invalid("mask is up to FF", c.title);
    v[field] = n;
    next = at + 1;
  }

  const n = v.data ? v.data.length : 0;
  if (c.key === "w0" && n && (n > 1 || v.data[0] > 0x7f)) return invalid("data is 7 bits (up to 7F)", c.title);
  if (c.bc === undefined && n > 1) return invalid("1 byte only", c.title);
  if (n > c.bc + 1) return invalid(`1 to ${c.bc + 1} bytes`, c.title);
  if (n && v.bc !== undefined && n !== v.bc + 1) {
    return invalid(
      `BC ${upperHex(v.bc)} is ${count(v.bc + 1, "byte")}, but data is ${count(n, "byte")}`,
      `BC is the byte count − 1. For ${count(n, "byte")}, type ${upperHex(n - 1)}`,
    );
  }
  if (c.read && c.bc !== undefined && v.bc === undefined) v.bc = (n || 1) - 1;
  return { v, next, last, pending };
}

function commandGuide(c, parsed, input, open, commandOnly = false) {
  const { next, last, pending } = parsed;
  const now = pending || (open && last >= 0 && !commandOnly) ? last : next;
  const tab = pending ? "" : c.fields[next];
  const complete = tab ? input + (open ? " " : "") + tab + "=" : undefined;
  const guide = [
    { text: c.key, state: "" },
    { text: "SA", state: "done" },
    ...c.fields.map((f, i) => ({ text: fieldLabel(c, f), state: i < now ? "done" : i === now ? "now" : "" })),
  ];
  return guideRow(guide, fieldHelp(c, c.fields[now]), complete, tab);
}

function fromArgs(q, raw, mask) {
  const input = "mipi " + raw;
  const open = !/\s$/.test(raw);
  const [sa, cmd, ...args] = q.split(/\s+/).map(token);
  const digits = readHex(sa.value);
  if ((sa.name && sa.name !== "sa") || (!sa.name && !digits)) return [errorRow("Type the SA first", EXAMPLE)];
  if (digits.length > 1) return [errorRow("sa is 0 to F", EXAMPLE)];
  if (!digits) {
    if (sa.value) return [errorRow(`${sa.word}: hex only`, EXAMPLE)];
    if (cmd) return [errorRow("sa is missing", "Order: sa, cmd")];
    return [saGuide(input, true, false)];
  }

  const commands = availableCommands(mask);
  if (!cmd) return open ? [saGuide(input, !!sa.name, true)] : cmdRows(commands, input, false);

  const typed = cmd.value.toLowerCase();
  if (open && (!cmd.name || cmd.name === "cmd") && !args.length) {
    const matches = commands.filter((candidate) => candidate.key.startsWith(typed));
    if (matches.length) {
      const prefix = input.trimEnd().slice(0, -cmd.word.length);
      return cmdRows(matches, prefix, !!cmd.name);
    }
  }
  const c = CMDS.find((c) => c.key === typed);
  if (cmd.name === "sa") return [errorRow("sa= is out of order", "Order: sa, cmd")];
  if (!c || (cmd.name && cmd.name !== "cmd")) {
    if (!args.length && (!cmd.name || cmd.name === "cmd") && (open || !typed)) {
      const matches = commands.filter((c) => c.key.startsWith(typed));
      if (matches.length) {
        const prefix = input.trimEnd().slice(0, -cmd.word.length);
        return cmdRows(matches, prefix, !!cmd.name);
      }
    }
    return [errorRow(`${cmd.word}: unknown command`, `Commands: ${commands.map((c) => c.key).join(" ")}`)];
  }
  if (c.key === "mw" && !mask) {
    return [errorRow("Masked Write is not set up", "Write its 8 command bits as masked_write in [ext.mipi] of config.toml")];
  }

  const parsed = parseFields(c, args, parseInt(digits, 16));
  if (parsed.error) return [parsed.error];
  const missing = c.fields.some((f) => !optional(c, f) && parsed.v[f] === undefined);
  if (missing) return [commandGuide(c, parsed, input, open)];

  const bits = encode(c, parsed.v, mask);
  const r = decode(bits, mask);
  const guide = r.commandOnly ? commandGuide(c, parsed, input, open, true) : null;
  const rows = bandRows(r, {
    copy: bits,
    copies: bitCopies(r, bits),
    hint: `Copy ${lengthText(r.length)}`,
    complete: guide ? guide.complete : undefined,
  });
  if (guide) rows.push(guide);
  return rows;
}

function readTable(text) {
  const lines = text.split(/\r?\n/).filter((l) => l.trim() !== "");
  if (lines.length < 2) return null;
  const head = lines[0].split("\t").map((s) => s.trim());
  const ci = head.findIndex((h) => h.toLowerCase() === "sclk");
  if (ci < 0) return null;
  const rows = lines.slice(1).map((l) => l.split("\t").map((s) => s.trim()));
  const cols = [];
  head.forEach((h, i) => {
    if (i === ci) return;
    const vs = rows.map((r) => (r[i] === undefined ? "" : r[i])).filter((v) => v !== "");
    if (vs.length && vs.every((v) => v === "0" || v === "1")) cols.push({ name: h || `Column ${i + 1}`, i });
  });
  return { ci, rows, cols };
}

// 表の終わり. 最後のBのクロックは書かないことがあるので, 最後の1ビットだけはなくてもよい.
// 最後のBより後の0(何も送っていない行)は捨てる.
function fitEnd(bits, mask) {
  const r = decode(bits, mask);
  const end = r.total + 2;
  if (r.total && bits.length === end - 1) return bits + "0";
  if (r.total && bits.length > end && /^0*$/.test(bits.slice(end))) return bits.slice(0, end);
  return bits;
}

// データの列だけを写したとき. 表は1ビットをSCLKの1と0の2行で書くので, 同じ値が2つずつ並び,
// SSCは1 1 0 0になる. 2つずつそろっていて, 間引くと誤りのないコマンドになるときだけ間引く
// (SSCは10なので, 1100で始まるビット列はほかの読み方では必ず誤り).
function fromColumn(bits, mask) {
  let s = bits.replace(/^0+/, "");
  if (!s.startsWith("1100")) return "";
  if (s.length % 2) s += s[s.length - 1];
  let half = "";
  for (let i = 0; i < s.length; i += 2) {
    if (s[i] !== s[i + 1]) return "";
    half += s[i];
  }
  half = fitEnd(half, mask);
  const r = decode(half, mask);
  return r.cmd && !r.next && !r.errors.length ? half : "";
}

// 表の1列. 最後のBのクロックは書かないことがあるので, 最後の1ビットだけはなくてもよい.
function readColumn(t, col, mask) {
  const clk = t.rows.map((r) => r[t.ci]);
  const d = t.rows.map((r) => r[col.i]);
  if (d.every((v) => v === "0" || v === "")) return { text: "No command" };
  let ssc = -1;
  for (let i = 1; i < d.length; i++) {
    if (clk[i] === "0" && clk[i - 1] === "0" && d[i - 1] === "1" && d[i] === "0") {
      ssc = i;
      break;
    }
  }
  if (ssc < 0) return { text: "SSC not found (data falls from 1 to 0 while SCLK stays 0)" };
  let bits = SSC;
  for (let j = ssc; j < d.length; j++) if (clk[j] === "1") bits += d[j] === "1" ? "1" : "0";
  bits = fitEnd(bits, mask);
  const r = decode(bits, mask);
  if (r.next) {
    return { text: `${13 - r.length} more bits for the command frame · The command frame is 13 bits (SA 4, command 8, parity 1). ${r.length} typed` };
  }
  if (r.errors.length) {
    const error = r.errors[0];
    const sub = error.length ? `${r.cmd.title} is ${r.total} bits. ${r.length} typed` : error.sub;
    return { text: error.title + " · " + sub };
  }
  const title = describe(r);
  return {
    text: `${title} · ${parityErrors(r).length ? "parity NG" : "parity OK"}`,
    copy: bits,
    copies: [copyItem(`Copy bits  ${bits}`, bits), copyItem(`Copy  ${title}`, title)],
  };
}

export function search(query, ctx) {
  const mask = maskCmd(ctx);
  const raw = ctx.raw === undefined ? query : ctx.raw;
  const q = query.trim();
  if (!q) {
    const clip = ctx.clipboard || "";
    if (onlyBits(clip)) {
      const bits = clean(clip);
      const half = fromColumn(bits, mask);
      if (half) return breakdown(half, mask, "From the clipboard · 2 rows per bit");
      if (bits.length >= 15 && bits.length <= 400) return breakdown(bits, mask, "From the clipboard");
    }
    const t = readTable(clip);
    if (t) {
      if (!t.cols.length) return [{ title: "No data column (only 0 and 1) in the table", subtitle: "", copy: "" }];
      return t.cols.map((c) => {
        const r = readColumn(t, c, mask);
        return { title: c.name, subtitle: r.text, copy: r.copy || r.text, copies: r.copies };
      });
    }
    return [saGuide("mipi ", false, false)];
  }
  if (q === "0" || q === "1") {
    return [...cmdRows(availableCommands(mask), `mipi ${q} `, false), ...bandRows(decode(q, mask))];
  }
  if (onlyBits(q)) {
    const bits = clean(q);
    const half = fromColumn(bits, mask);
    if (half) return breakdown(half, mask, "2 rows per bit");
    if (bits.length >= 2) return breakdown(bits, mask);
  }
  return fromArgs(q, raw, mask);
}
