# Hikidashi(引き出し)

日本語のファイルも, もらったパスも, すぐ開くWindows用ランチャー.

<a href="https://maonthemoon.github.io/hikidashi/">
  <picture>
    <source media="(max-width: 767px) and (prefers-color-scheme: dark)" srcset="docs/images/demo-narrow-dark.webp">
    <source media="(max-width: 767px)" srcset="docs/images/demo-narrow-light.webp">
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/demo-dark.webp">
    <img src="docs/images/demo-light.webp" alt="Hikidashiの動くデモ: ローマ字で日本語, パスを貼る, ChatGPTに聞く, 長い質問, アプリ, 計算">
  </picture>
</a>

[ダウンロード](https://github.com/maonthemoon/hikidashi/releases/latest) | [紹介のページ](https://maonthemoon.github.io/hikidashi/)(6つの場面を選んで見られます) | [マニュアル](https://maonthemoon.github.io/hikidashi/manual.html)

ホットキーで入力欄を出し, 名前の一部を打って`Enter`で開きます. `kaigi`と打てば, 「会議」の付くファイルが出ます. 日本語入力に切り替えたり, 変換したりは要りません.

## 強み

名前を打って開くのは, どのランチャーも同じです. Hikidashiは, そこで起きる変換, 貼り直し, 探し直しの手間を減らします.

- **変換しないで, 日本語のファイルやフォルダーを探す**: ローマ字を辞書で漢字とかなに広げて探します(`kaigi`→会議, `pawa-`→パワー). 英語の単語はカタカナにも広げます(`floorplan`→フロアプラン). ウィンドウを出すと日本語入力はオフになります.
- **もらったパスを, 貼ってそのまま開く**: 引用符付きでも, `/mnt/c/...`でも, `%APPDATA%\...`でも開きます. 共有フォルダーやWSLのパスも, そのまま貼れます.
- **見つからなければ, そのままChatGPTへ**: いつものブラウザーのChatGPTに打った文を渡すので, APIキーも追加の契約も要りません. `Enter`を押すとChatGPT専用のブラウザーを開き, 読み込みが済んだら文を入れて送ります. 待っている間もほかの作業を続けられます. 長い質問は, 見出しや箇条書きを整えて見ながら書けます.
- **BoxもWSLも, 同じ入力欄で**: `bx `でBox Drive, `w `でWSLのホームを探します. ふだんの一覧には混ざりません.
- **電卓を開かず, RFまで**: `=`と空白で計算のモードに入り, 16進数と2進数, dBm, VSWR, 共振, MIPI RFFEを計算します.

アプリ, ChromeとEdgeのブックマーク, Windowsの設定, クリップボードの履歴, プロセスの終了も同じ入力欄です. PowerShellなどのスクリプトと, JavaScriptの拡張も足せます.

試すのも簡単です. 約6MBのexe 1つで動き, インストールも, 管理者権限も, アカウントも要りません.

## 向いている人, 向いていない人

| 向いている | 向いていない |
|---|---|
| 日本語のファイルを, 1日に何度も開く | 拡張をストアから探して, 機能を増やしたい |
| メールやチャットで, ファイルのパスをよく受け取る | ファイルの中身まで探したい(名前だけを探します) |
| 調べものの多くを, ブラウザーのChatGPTで済ませる | ウィンドウの整列, 定型文, 通貨の換算もまとめたい |
| WindowsとWSLを行き来する, 16進数やdBmをよく使う | AIの答えを, ランチャーの中で読みたい |

拡張をたくさん使うならRaycastやFlow Launcher, Windowsの道具をまとめて使うならPowerToysなどと使い分けてください. ホットキーを分ければ, 一緒に使えます.

## インストール

動作環境はWindows 10とWindows 11(64ビット)です. 追加で入れるものはありません. Chrome, Edge, VS Code, WezTerm, Windows Terminal, WSL, Box Driveは, あれば使います.

1. [Releases](https://github.com/maonthemoon/hikidashi/releases/latest)から`Hikidashi-x.y.z.zip`をダウンロードし, 好きな場所(例: `ドキュメント\Hikidashi`)に展開します.
2. 展開した中の`bin\Hikidashi.exe`を起動します. 署名していないので, 「WindowsによってPCが保護されました」と出たら「詳細情報」→「実行」を押します.
3. ホットキーを聞かれたら, 使うキー(例: `Alt+Space`)を押します. Hikidashiはタスクトレイに常駐します. トレイのアイコンにポインターを置くと, 版とホットキーが出ます.

Windowsと一緒に起動するかは, 初めて起動したときに聞かれます. あとからでも, トレイのメニューで切り替えられます.

ZIPの中はgitで入れた場合と同じ置き方です. `bin`(exe), `data`(ローマ字で探すための辞書), `docs`(マニュアル)は, フォルダーごと置いてください. スマート アプリ コントロールがオンのPCでは起動できません([マニュアル](https://maonthemoon.github.io/hikidashi/manual.html#smart-app-control)).

### gitを使う場合

cloneして, `bin\Hikidashi.exe`を起動します(最新のリリースと同じexeで, 辞書は`data`にあります).

```sh
git clone https://github.com/maonthemoon/hikidashi.git
```

### 更新

トレイのメニューの`Quit`で終了し, 新しいZIPで置き換えて(gitなら`git pull`して), もう一度起動します. 動いている間はexeを上書きできません. 設定と学習は残ります. v0.2.15までのZIPは置き方が違うので(辞書が`bin`か`data`の中), そこから更新するときは古いフォルダーの中身を消してから展開してください.

### アンインストール

トレイのメニューの`Start with Windows`を外して`Quit`し, 展開した(またはcloneした)フォルダーと, `%APPDATA%\Hikidashi`, `%LOCALAPPDATA%\Hikidashi`を消します.

## 使い方

1. ホットキーを押します.
2. 名前の一部を打ちます. 飛び飛びの文字(`pwpt`→PowerPoint)でも, ローマ字でも, 貼ったパスでもかまいません.
3. `Enter`で1行目を開きます. ほかの行は`↑` `↓`で選びます.

よく使う操作です. すべての操作は[マニュアル](https://maonthemoon.github.io/hikidashi/manual.html#keys)にあります(トレイの`Manual`でも開けます).

| キー | 動き |
|---|---|
| `Enter` | 選んだ行を開く. 一致がなければChatGPTに聞く(`1200*1.1`のような式だけなら計算する) |
| `Ctrl+Enter` / `Ctrl+Alt+Enter` | 打った文字をChatGPTに聞く / Googleで検索する |
| `Shift+Enter` | 長い質問を書くウィンドウにする(続けて`Enter`で送る) |
| `Alt+Enter` | そのフォルダーにターミナルで入る |
| `Alt+S` / `Alt+M` | 設定画面 / マニュアルを開く |
| `Ctrl+Shift+Enter` | 管理者として実行する |
| `Tab` | 選んだ行を入力欄に入れて, 続きを打つ |
| `→`(入力欄の終わりで) | 操作を選ぶ(フォルダーを開く, パスをコピーなど) |
| `Ctrl+S` | 計算などの結果を保存する(`snap `で見る) |
| 左ボタンを押したまま動かす | ウィンドウを動かす(後ろの数字を見ながら計算するときなど). 次に出すときはいつもの位置に戻る |
| `Esc` | 隠す. 書くウィンドウは`Esc`まで閉じない. 書きかけは残り, 次は検索から始まる(空の入力欄で`Shift+Enter`を押すと続きを書ける) |
| `Ctrl+Alt+Space`(ほかのアプリで) | 選んだ文字を入れてHikidashiを出す |

先頭に次の文字と空白を打つと, その種類だけになります.

| 先頭 | 種類 | 先頭 | 種類 |
|---|---|---|---|
| `a ` | アプリ | `bx ` | Box Drive |
| `f ` | ファイルとフォルダー | `g ` | Googleで検索する |
| `b ` | ブックマーク | `c ` | ChatGPTへの長い質問 |
| `k ` | 動いているソフト(`Enter`でそのソフトのプロセスを全部終わらせる. 2つ以上のプロセスか窓のないプロセスは, `Enter`をもう一度押したときに終わらせる) | `cb ` | クリップボードの履歴 |
| `w ` | WSLのホーム | `= ` | 計算(結果は`Ctrl+S`で保存) |
| `snap ` | `Ctrl+S`で保存した計算の結果 | `cal ` | Outlookの予定 |

ウィンドウの一番下には, そのとき使えるキー(`? Help`, `Enter Open · → Actions · Tab Complete`など)が出ます. 入力欄の左の印は, 今のモードと, そのモードに入るために打つ語です(`calc =`なら`= `). 何も絞っていないときの`All ▾`の印をクリックすると, ボタンでモードを選べます. `All`で全部を探す状態に戻り, `More`で`?`の一覧を開けます.

`?`だけを打つと, 使えるキーワード, Windowsの操作, 計算の例, 検索の書き方, キー操作の一覧が出ます. `? rf`のように語を足すと絞れます.

ファイルは, `*.pdf`, `ext:docx,xlsx`, `kind:excel`, `in:案件`, `modified:7d`でも絞れます. 複数の条件をすべて満たすものは`&`か空白でつなぎます. たとえば`*.pdf & in:案件`(`*.pdf in:案件`)は案件フォルダー内のPDF, `kind:pdf 見積`は名前に見積を含むPDF, `*.pdf | *.pptx`はPDFまたはPowerPointを探します.

キーと先頭の文字は, トレイの`Settings`で変えられます. 入力欄の左の印をクリックしたときに出るモードは, `Keywords`の`Mode buttons`で5個まで選べます. 枠をドラッグすると, ボタンを並べ替えられます. よく開くファイル, フォルダー, アプリ, Webページは, `Settings`の`Aliases`で短い語に割り当てられます(`mitsumori`で`見積.xlsx`を開くなど).

### 保存されるもの

| 場所 | 中身 |
|---|---|
| `%APPDATA%\Hikidashi\config.toml` | 設定. 設定画面で変える(メモ帳でも直せる) |
| `%APPDATA%\Hikidashi\learn.tsv`, `history.txt`, `compose.json` | 学習, 入力の履歴, 長い質問の書きかけと送った文 |
| `%APPDATA%\Hikidashi\snapshots.json` | `Ctrl+S`で保存した結果 |
| `%APPDATA%\Hikidashi\state.txt`, `apps.txt`, `hikidashi.log` | ホットキー, アプリの一覧, 件数と時間とエラーの記録 |
| `%LOCALAPPDATA%\Hikidashi` | 同梱の拡張の写しと, 取ってきた辞書(`data`に辞書がないときだけ) |

どれもこのPCに残すだけで, どこにも送りません. Hikidashiが自分から通信するのは, 辞書が見つからず, [取ってくる](https://maonthemoon.github.io/hikidashi/manual.html#faq-romaji)ときだけです.

## 困ったとき

[よくある質問](https://maonthemoon.github.io/hikidashi/manual.html#faq)を見てください. 不具合や要望は[Issues](https://github.com/maonthemoon/hikidashi/issues)で知らせてください. `hikidashi.log`を添えるときは, フォルダーの場所やユーザー名が入っていないか, 先に中身を確かめてください.

## 開発者向け

プルリクエストを送る前に, [Issues](https://github.com/maonthemoon/hikidashi/issues)で相談してください.

### ビルド

Rust + Win32です. Linux(x86_64, aarch64)から`x86_64-pc-windows-gnu`向けにクロスコンパイルします.

1. Rustのターゲット`x86_64-pc-windows-gnu`と, mingw-w64(`gcc-mingw-w64-x86-64`)を入れます.
2. 次を実行します. テストのあと, `out/Hikidashi.exe`ができます(`bin/Hikidashi.exe`はリリースした版なので上書きしません).

```sh
./tools/build-exe.sh
```

`v`で始まるタグをpushすると, [GitHub Actions](.github/workflows/build.yml)がテストとビルドを行ってZIPをReleasesに置き, `bin/Hikidashi.exe`も差し替えます(手で更新しません). 版は[`Cargo.toml`](Cargo.toml)で決めます.

### テスト

[`crates/core`](crates/core)(検索, 並び順, 計算, 設定の読み書き)はWindowsに依存しないので, Linuxで確かめられます. [`crates/app`](crates/app)は画面とOSの部分です.

```sh
cargo test
```

### そのほかの作り直し

- 辞書: [`tools/update-dict.sh`](tools/update-dict.sh)で, [skk-dev/dict](https://github.com/skk-dev/dict)から`data/`に取ってきます. GPLなのでexeには入れず, 別のファイルとして配ります.
- ライセンス表記: 依存を変えたら, `uv run tools/make-notices.py`で[`THIRD-PARTY-NOTICES.txt`](THIRD-PARTY-NOTICES.txt)を作り直します.
- アイコン: `uv run tools/make-icon.py`で[`assets/hikidashi.ico`](assets/hikidashi.ico)を作ります.
- READMEの動く画像: `uv run tools/make-demo.py`で, 紹介のページのデモを`docs/images/`に書き出します.
- `docs/`のHTMLは, 別に置いた元のファイルから[`tools/build-manual.sh`](tools/build-manual.sh)で作ります(元のファイルはこのリポジトリに入っていません).

## ライセンス

[MIT](LICENSE) © 2026 maonthemoon

exeに入るものなどの表記は[`THIRD-PARTY-NOTICES.txt`](THIRD-PARTY-NOTICES.txt)にあります. 同梱の辞書(SKK-JISYO.L)は[GPL](data/SKK-JISYO.L-COPYING.txt)です.
