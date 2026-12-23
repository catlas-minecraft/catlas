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
```

512×512px固定の符号付き座標のタイルを `<out>/<zoom>/<x>/<y>.png` に出力します。

### Slippy Map

標準ではz8〜17の10段階を生成します。`--min-zoom` で最小ズームを0〜17の範囲で指定できます。

```bash
# 等倍のみ
catlas render <region-directory> --min-zoom 17 --out ./tiles
```

z17では1ブロックが1px、1 regionが1タイルです。region座標 (x, z) をそのまま使い、例えば (-1, -1) は `17/-1/-1.png` に出力します。
親タイルの座標は各軸を2で割り、負の無限大に向けて切り下げます。標準XYZのビューアでは座標変換が必要です。
ズームを1段下げるごとに子タイルを最大4枚まとめ、透明度を考慮して縦横を半分に縮小します。z8では1 regionが1pxになります。
未生成部分は透明になり、全透明のタイルは保存しません。

旧オフセット版とは座標の対応が変わります。過去の出力は自動削除されないため、再生成には空の出力先を使用してください。

## Paperプラグイン

Paper 26.3、Java 25、macOS arm64 / Linux x86_64（glibc）向けです。KotlinがPaperのイベント、SQLite、S3同期を担当します。RustはFFM経由でチャンク描画とPNGの生成を行います。CLIのインストールは不要です。

### 導入

1. サーバーを停止し、GitHub Actionsの `catlas-paper` 成果物から `catlas-paper-*-all.jar` を取り出してPaperの `plugins/` に配置します。旧ビルドの `catlas-paper-0.1.0.jar` にはKotlinランタイムが含まれないため、古いJARは取り除き、CatlasのJARは1つだけにしてください。`plugins/Catlas/` の設定やデータはそのまま使えます。
2. Javaの起動オプションに `--enable-native-access=ALL-UNNAMED` を追加します。この指定はクラスパス上の全コードに適用されます。
3. [設定例](paper/src/main/resources/config.yml)を `plugins/Catlas/config.yml` に保存します。初回起動時に自動生成されたファイルも使えます。バケット名が空の間は描画を開始しません。
4. `worlds` に読み込み済みのワールド名と専用の `prefix` を指定します。`storage.bucket` は作成済みのバケット名に変更してください。S3互換サービスの場合は `endpoint`、署名用の `region`、`path-style` も設定します。AWS S3では `endpoint` は空欄にできます。
5. サーバープロセスにはAWS SDKの標準認証情報を設定します。環境変数なら `AWS_ACCESS_KEY_ID`、`AWS_SECRET_ACCESS_KEY`、必要に応じて `AWS_SESSION_TOKEN` を使います。対象prefixへのGetObject、PutObject、DeleteObjectと、未作成キーの404判定に必要なListBucketを許可します。
6. 起動後に設定を編集した場合は `/catlas reload` を実行します。初回は `/catlas render world` で保存済みの地形を描画します。

S3キーは `<prefix>/<zoom>/<x>/<y>.png` です。例えば `tiles/world/17/-1/0.png` になります。全透明に変わったタイルはS3から削除します。他の用途や別サーバーとprefixを共有しないでください。

### 運用

コマンドには `catlas.admin` 権限が必要です。既定ではOPに付与されます。

| コマンド | 動作 |
| --- | --- |
| `/catlas render <world>` | 保存済みの.mcaファイルを一括描画し、保留中の差分も反映 |
| `/catlas update <world>` | 記録済みの更新とS3同期をすぐに実行 |
| `/catlas status` | 現在の処理やエラーを表示 |
| `/catlas cancel` | 実行中の処理を中断。記録済みの変更と未送信タイルは保持 |
| `/catlas reload` | 待機中に設定を再読み込み |

- `render.full-render-on-startup` は既定で無効です。`render.incremental.enabled` は既定で有効で、30秒ごとに変更をまとめます。無効にすると手動更新になり、未送信タイルの再試行は続きます。
- ブロックの設置・破壊、爆発、流体移動、ピストン、新規チャンクなどから更新を検出します。イベントを発生させない外部編集や未対応の変更は保存後に一括描画してください。描画には既存CLIの色テーブルと読み取り対応形式を使います。
- `render.min-zoom` は0〜17です。`render.workers` はスナップショット変換、`storage.upload-concurrency` は送信の並列数です。いずれも1〜32です。
- `plugins/Catlas/catlas.db` に各チャンクの南端16列の高さ、更新待ち、生成世代と送信済み世代を保存します。`cache/<world UUID>/` に未送信分を含む画像を保持します。停止中にDBとキャッシュを一緒にバックアップしてください。出力先を変更した場合は一括描画を実行してください。

### ビルド

JDK 25とRust stableを用意し、リポジトリのルートから実行します。

```sh
cargo test --workspace --locked
cd paper
./gradlew build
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
