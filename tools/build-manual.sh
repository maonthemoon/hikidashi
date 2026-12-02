#!/bin/sh
# マニュアル(docs/manual.html)と紹介のページ(docs/index.html. GitHub Pagesのトップ)を,
# 開発用の文書の元のファイル(dev/docs/manual-src/, dev/docs/site-src/)から作り直す.
# anthropic-htmlスキルのbuild_html.pyでCSSを埋め込み, 見出しの明朝を使う文字だけ埋め込む.
# 公開するファイルのCSSのコメントから, 他社のサイト名と出どころの記述を消す(wakudoriのG2と同じ).
set -eu
cd "$(dirname "$0")/.."
export SOURCE_DATE_EPOCH=1767225600 # 埋め込む書体の日時を固定し, 中身が同じなら同じファイルになるようにする
SKILL="${ANTHROPIC_HTML:-$HOME/.claude/skills/anthropic-html}"
uv run "$SKILL/scripts/build_html.py" dev/docs/manual-src/index.html docs/manual.html
uv run "$SKILL/scripts/build_html.py" dev/docs/site-src/index.html docs/index.html
python3 - <<'PY'
import re
# マニュアルの左上と見出しの上の版(`Hikidashi 0.2.27`)を, Cargo.tomlの版にそろえる(元のファイルの版が古いままでもよい)
ver = re.search(r'^version = "([^"]+)"', open("Cargo.toml", encoding="utf-8").read(), re.M).group(1)
for p in ["docs/manual.html"]:
    s = open(p, encoding="utf-8").read()
    s, n = re.subn(r'(<p class="(?:nav-group__title|docs-eyebrow)">Hikidashi )[0-9][0-9A-Za-z.\-]*(</p>)', lambda m: m.group(1) + ver + m.group(2), s)
    open(p, "w", encoding="utf-8").write(s)
    print(p + ": 版を" + ver + "にした(" + str(n) + "か所)")
words = r"(?:Anthropic|anthropic|Claude|公開CSS|research/)"
for p in ["docs/manual.html", "docs/index.html"]:
    s = open(p, encoding="utf-8").read()
    s = re.sub(r"/\*(?:(?!\*/)[\s\S])*?" + words + r"(?:(?!\*/)[\s\S])*?\*/", "", s)
    open(p, "w", encoding="utf-8").write(s)
    left = re.findall(r"(?i)anthropic|claude", s)
    print(p + ": 他社名の残り", len(left), "件")
PY
# 本文とコードの書体も埋め込み, どのページを開いてもWebを見にいかないようにする(K46, K53. wakudoriと同じ)
uv run tools/embed-fonts.py docs/manual.html
uv run tools/embed-fonts.py docs/index.html
