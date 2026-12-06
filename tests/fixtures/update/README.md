# Fixtures de assinatura (SPEC-UPD R15c, R16)

Gerados uma vez com `openssl` 3 e uma chave **de teste**, descartada depois (a privada não está aqui e não
é a chave de publicação: `packaging/release-key.pub` nunca contém a chave deste diretório).

- `test-key.pub`: chave pública Ed25519 de teste (PEM, saída de `openssl pkey -pubout`).
- `manifest.json` e `manifest.json.sig`: manifesto de exemplo e a assinatura feita por
  `openssl pkeyutl -sign -rawin` (64 bytes). O app confere com a mesma função usada em produção.
- `keys/*.pub`: chaves públicas (PEM, sem a extensão `.pem`, que o `.gitignore` ignora e o contêiner recusa) que **não** são Ed25519 (X25519, RSA, P-256, Ed448), recusadas por R16.
