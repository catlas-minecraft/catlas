# Catlas
Catlas is a vanilla-like map renderer for Minecraft.

![Catlas rendererd region](./assets/-2.0.gif)

## Features

- [x] Slippy Map tile rendering
- [ ] cli (Work in progress)
- [ ] Multi threading
- [ ] Web Map
- [ ] Running as a plugin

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
