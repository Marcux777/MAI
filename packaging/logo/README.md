# Logo da MAI

`mai-logo.png` (1254×1254) é o original; as demais são reduções (Lanczos). O app embute
`rust/crates/mai-desktop/assets/mai-logo-68.png` na barra superior e pede ao tema o ícone `br.local.mai`.

Instalação local do ícone e do atalho:

```bash
for s in 32 48 64 128 256 512; do
  install -Dm644 packaging/logo/mai-logo-$s.png ~/.local/share/icons/hicolor/${s}x${s}/apps/br.local.mai.png
done
install -Dm644 packaging/br.local.mai.desktop ~/.local/share/applications/br.local.mai.desktop
```
