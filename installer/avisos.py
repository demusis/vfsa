"""Gera THIRD_PARTY.md a partir de `cargo metadata`. Uso (na raiz do projeto):
    cargo metadata --format-version 1 | python -I installer/avisos.py > THIRD_PARTY.md
"""
import json
import sys

d = json.load(sys.stdin)
ws = set(d["workspace_members"])
rows = sorted(
    (p["name"], p["version"], p.get("license") or "não declarada", p.get("repository") or "")
    for p in d["packages"]
    if p["id"] not in ws
)
out = sys.stdout
out.reconfigure(encoding="utf-8", newline="\n")
out.write("""# Componentes de terceiros

O VFSA é distribuído sob a licença MIT e incorpora os componentes
abaixo, cada um sob a sua própria licença. Os textos integrais das licenças
estão nos repositórios indicados.

## MediaInfoLib

- `MediaInfo.dll` 26.10, distribuída sem modificação. BSD-2-Clause,
  Copyright (c) MediaArea.net SARL. Texto da licença em `MediaInfo-License.html`.
  https://mediaarea.net/MediaInfo

## MediaConch

- O formato de política XML e os nomes dos operadores seguem o MediaConch
  (BSD-2-Clause, Copyright (c) MediaArea.net SARL), cujas políticas o VFSA
  importa.
- A tabela de elementos Matroska do VFSA é gerada a partir do arquivo
  `MatroskaSchema.xml` do MediaConch (mesma licença e titular).
  https://github.com/MediaArea/MediaConch_SourceCode

## Bibliotecas Rust

Lista de todas as dependências resolvidas pelo Cargo (inclui as usadas apenas
em outras plataformas). Onde há mais de uma licença, o VFSA usa a permissiva.

| Pacote | Versão | Licença | Repositório |
|---|---|---|---|
""")
for name, ver, lic, repo in rows:
    out.write(f"| {name} | {ver} | {lic} | {repo} |\n")
