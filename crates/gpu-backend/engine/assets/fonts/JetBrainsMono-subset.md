# JetBrains Mono NL subset

`JetBrainsMonoNL-Regular-subset.ttf` is JetBrains Mono NL Regular (the
no-ligatures cut) from the JetBrains Mono 2.304 release
(<https://github.com/JetBrains/JetBrainsMono/releases/tag/v2.304>),
licensed under the SIL Open Font License 1.1: see
`LICENSE-JetBrainsMono.txt`. The licence names no Reserved Font Name, so
the subset keeps the family name.

The GPU engine bundles it behind its `bundled-mono` feature as the last
`monospace` face, for hosts with no system fixed-pitch face (the web
canvas host, the iOS and Android GPU shells).

Made with fontTools:

```
pyftsubset JetBrainsMonoNL-Regular.ttf \
  --unicodes="U+0020-007E,U+00A0-017F,U+2010-2027,U+2030-203A,U+20AC,U+2190-2195,U+2500-259F,U+25A0-25FF,U+FFFD" \
  --layout-features='kern' --no-hinting --desubroutinize \
  --output-file=JetBrainsMonoNL-Regular-subset.ttf
```

Basic Latin, Latin-1 and Latin Extended-A, general punctuation, the
euro sign, arrows, box drawing, block elements, geometric shapes and the
replacement character.
