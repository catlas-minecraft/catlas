# Catlas
Catlas is a vanilla-like map renderer for Minecraft.

![Catlas rendererd region](./assets/-2.0.gif)

## Features

- [x] Slippy Map tile rendering
- [ ] cli (Work in progress)
- [ ] Multi threading
- [ ] Web Map
- [x] Running as a Paper plugin

## Usage

```bash
catlas render <region-directory> --out ./out
catlas render <region-directory> --format png --out ./png-tiles
```

出力形式は `--format gif`（既定）または `--format png` で指定します。GIFは最大256色で、半透明は表現できません。

512×512px固定の符号付き座標のタイルを `<out>/<zoom>/<x>/<y>.gif` に出力します。

### world.json

CLI は出力先直下、Paper は各ワールドの S3 prefix 直下に [world.json](fixtures/world.json) を自動生成します。Paper は起動・再読み込み後に最初の同期が成功すると公開し、送信失敗時は次回の同期で再試行します。生成ファイルへの手編集は上書きされます。

```json
{
  "version": 1,
  "tiles": {
    "path": "{z}/{x}/{y}.gif",
    "size": 512,
    "minZoom": 8,
    "maxZoom": 17
  }
}
```

Catlas Web の world に公開 URL（例 `/tiles/world/world.json`）を `configUrl` として登録します。マップは JSON の URL を基準に `tiles.path` を解決します。`{z}` はズーム、`{x}` と `{y}` はそれぞれワールドの X、Z 方向の符号付きタイル番号です。別オリジンから配信する場合は JSON と画像の両方に CORS を設定してください。

### Slippy Map

標準ではz8〜17の10段階を生成します。`--min-zoom` で最小ズームを0〜17の範囲で指定できます。

```bash
# 等倍のみ
catlas render <region-directory> --min-zoom 17 --out ./tiles
```

z17では1ブロックが1px、1 regionが1タイルです。region座標 (x, z) をそのまま使い、例えば (-1, -1) は `17/-1/-1.gif` に出力します。
親タイルの座標は各軸を2で割り、負の無限大に向けて切り下げます。標準XYZのビューアでは座標変換が必要です。
ズームを1段下げるごとに子タイルを最大4枚まとめ、透明度を考慮して縦横を半分に縮小します。z8では1 regionが1pxになります。
未生成部分は透明になり、全透明のタイルは保存しません。

旧オフセット版とは座標の対応が変わります。過去の出力は自動削除されないため、再生成には空の出力先を使用してください。

## 地図色パレット

CLI と Paper は、保存済みチャンクの `DataVersion` ごとに地図色とブロック状態の既定値を選びます。1.16〜26.3 の正式版を収録しています。正式版の間は直前の正式版、20w17a〜1.16 未満は 1.16、収録範囲より新しい版は最後の収録版を使います。未知のブロックは表面の探索時に読み飛ばします。新しいチャンク形式の読み取りや Paper 本体の対応バージョンは別途確認が必要です。

パレットの更新後は CLI で空の出力先に再描画してください。Paper では MCA ヘッダーに変更がない場所にも新しい配色を反映するため、各ワールドで `/catlas render <world>` を実行します。

### 開発用のパレット更新

通常の Rust ビルドと描画は [生成済みテーブル](crates/catlas-colors/src/generated.rs) を使用します。パレットの生成時だけ JDK 25 と [Kotlin ツール](tools/palette) が必要です。リポジトリ直下で実行します。

```sh
# 現在の収録範囲を再生成
./paper/gradlew -p tools/palette generate
# 例として 26.4 までの正式版を追加
./paper/gradlew -p tools/palette generate -PaddVersion=26.4
# ファイルを変更せず再生成結果と比較
./paper/gradlew -p tools/palette verify
```

初回は Mojang の公式サーバー JAR と必要なマッピングを取得します（40版で約2.23 GB）。各版を別 JVM で初期化して全状態の地図色を抽出します。サーバーやワールドは起動しません。取得物・抽出結果・ログは `tools/palette/build/cache` に保存します。空き容量が 2.5 GB 未満の場合は抽出済みの JAR とマッピングを破棄します。抽出ロジックの変更時は `./paper/gradlew -p tools/palette clean generate` でキャッシュを削除して再取得してください。

生成時に Catlas の水没判定を適用し、同じ結果の分岐を共有してブロック ID ごとに変更履歴だけを保存します。全状態と既定値を省略した状態の両方を照合します。新しい版で内部 API が変わった場合は `Extract.kt` と対象版のログを確認してください。生成結果をレビューし、テストを実行してからテーブルをコミットします。

## Paperプラグイン

Paper 1.20.1（Java 17）と Paper 26.3（Java 25）で同じ JAR を使えます。対応環境は macOS arm64 / Linux x86_64（glibc）です。Kotlinが保存済みのリージョンファイルの走査、SQLite、S3同期を担当します。KotlinからJNA経由でRustを呼び出し、MCAヘッダーの比較、チャンク描画、PNG生成を行います。CLIのインストールは不要です。

### 導入

1. サーバーを停止し、GitHub Actionsの `catlas-paper` 成果物から `catlas-paper-*-all.jar` を取り出してPaperの `plugins/` に配置します。旧ビルドの `catlas-paper-0.1.0.jar` にはKotlinランタイムが含まれないため、古いJARは取り除き、CatlasのJARは1つだけにしてください。`plugins/Catlas/` の設定やデータはそのまま使えます。
2. Java 25 を使う場合は起動オプションに `--enable-native-access=ALL-UNNAMED` を追加します。この指定はクラスパス上の全コードに適用されます。
3. [設定例](paper/src/main/resources/config.yml)を `plugins/Catlas/config.yml` に保存します。初回起動時に自動生成されたファイルも使えます。バケット名が空の間は描画を開始しません。
4. `worlds` に読み込み済みのワールド名と専用の `prefix` を指定します。`storage.bucket` は作成済みのバケット名に変更してください。S3互換サービスの場合は `endpoint`、署名用の `region`、`path-style` も設定します。AWS S3では `endpoint` は空欄にできます。
5. サーバープロセスにはAWS SDKの標準認証情報を設定します。環境変数なら `AWS_ACCESS_KEY_ID`、`AWS_SECRET_ACCESS_KEY`、必要に応じて `AWS_SESSION_TOKEN` を使います。対象prefixへのGetObject、PutObject、DeleteObjectと、未作成キーの404判定に必要なListBucketを許可します。
6. 起動後に設定を編集した場合は `/catlas reload` を実行します。初回は `/catlas render world` で保存済みの地形を描画します。

`render.format` は `gif`（既定）または `png` を指定します。既存のPNG出力を続ける場合は `render.format: png` を設定してください。形式ごとに更新履歴とキャッシュを保持します。切り替え後は `/catlas reload` と `/catlas render world` を実行してください。以前の形式のファイルは残ります。

既定のS3キーは `<prefix>/<zoom>/<x>/<y>.gif` です。例えば `tiles/world/17/-1/0.gif` になります。全透明に変わったタイルはS3から削除します。他の用途や別サーバーとprefixを共有しないでください。

### 運用

コマンドの解析と補完には Paper 同梱の Brigadier を使います。`render` と `update` では有効なワールド名を Tab キーで補完できます。

コマンドには `catlas.admin` 権限が必要です。既定ではOPに付与されます。

| コマンド | 動作 |
| --- | --- |
| `/catlas render <world>` | 保存済みの全リージョンを強制再描画 |
| `/catlas update <world>` | 全MCAヘッダーを今すぐ比較し、差分を描画してS3と同期 |
| `/catlas status` | 現在の処理やエラーを表示 |
| `/catlas cancel` | 実行中の処理を中断。記録済みの変更と未送信タイルは保持 |
| `/catlas reload` | 待機中に設定を再読み込み |

### 保存済みワールドの差分更新

描画対象はPaperがディスクに保存した `.mca` です。未保存の変更は次の保存後のスキャンで反映します。描画のためにチャンクをロードしたり、ワールドを強制保存したりしません。起動時のスキャンはサーバー停止中の変更も対象にします。

[config.yml](paper/src/main/resources/config.yml) の `render.incremental` で次の項目を設定できます。

| 設定 | 既定値 | 動作 |
| --- | --- | --- |
| `enabled` | `true` | 定期スキャンを有効にする。無効でも手動更新と未送信タイルの再試行は可能 |
| `scan-on-startup` | `true` | 自動更新が有効なら起動・設定再読み込み時にもスキャン |
| `interval-seconds` | `300` | スキャンと未送信タイルの再試行間隔（1秒以上） |
| `settle-seconds` | `2` | 直近に書き込まれたファイルを次の自動スキャンまで保留する期間（0で待機なし） |
| `max-regions-per-run` | `32` | 自動スキャン1回あたりの処理上限。ワールドごとに適用し、続きは次回に処理（0で無制限） |
| `full-render-threshold` | `256` | 変更数がこの値以上なら該当リージョンを丸ごと描画（1〜1024） |
| `verify-headers` | `false` | ファイルの更新日時とサイズが一致しても全ヘッダーを確認 |
| `redraw-on-identical-header` | `false` | ファイルが変わったのにヘッダーに差分がない場合もリージョン全体を再描画 |

初回や旧版からの移行時は比較用データがないリージョンを一度描画します。既存の設定ファイルは上書きしません。設定済みの `interval-seconds` は維持され、旧 `render.workers` は使いません。初回の描画を一度で完了させるには `/catlas render world` を実行してください。手動コマンドには上限と待機時間を適用しません。`render.full-render-on-startup: true` は自動差分更新の設定にかかわらず全体描画を行います。

更新日時またはサイズが変わったリージョンでは、先頭8 KiBのチャンク位置とタイムスタンプを比較します。変更されたチャンクと陰影に影響する南隣を描画し、画像が変わったタイルと親タイルを更新します。同じ秒に同じ場所へ上書きされると差分を見逃すことがあります。外部ツールで日時を保持して編集した場合などは `/catlas render <world>` で再描画してください。ファイル内のチャンク削除には対応しますが、ファイルごと取り除いたリージョンのS3タイルは自動削除しません。

`plugins/Catlas/catlas.db` に比較用ヘッダー、南端16列の高さ、更新待ち、生成世代と送信済み世代を保存します。読み取り中に変更を検出した場合や描画失敗時は比較情報を更新せず、再試行します。GIFでは `cache/<world UUID>-gif/`、PNGでは `cache/<world UUID>/` に未送信分を含む画像を保持します。停止中にDBとキャッシュを一緒にバックアップしてください。出力先を変更した場合は一括描画を実行してください。

`render.min-zoom` は0〜17、`storage.upload-concurrency` は送信の並列数（1〜32）です。

### ビルド

JDK 17とRust stableを用意し、リポジトリのルートから実行します。

```sh
cargo test --workspace --locked
cd paper
./gradlew build
# JDK 25 もインストール済みの場合は Paper 26.3 の API でもテスト可能
./gradlew -PmodernPaper test
```

通常のビルドは実行環境向けのライブラリを同梱します。出力は `paper/build/libs/catlas-paper-0.1.0-all.jar` です。両環境対応のJARは [CI](.github/workflows/paper.yml) で生成します。macOS arm64上でDockerを使って両環境向けにビルドする場合は、ルートから以下を実行します。

```sh
cargo build --locked --release -p catlas-ffi
mkdir -p paper/natives/macos-arm64
cp target/release/libcatlas_ffi.dylib paper/natives/macos-arm64/
tar -cf - Cargo.toml Cargo.lock src crates paper/Dockerfile.native | \
  docker build --platform linux/amd64 --output type=local,dest=paper/natives -f paper/Dockerfile.native -
cd paper
./gradlew -Pprebuilt build
```
