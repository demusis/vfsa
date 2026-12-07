# Esquema Matroska do MediaConch

- Arquivo: `MatroskaSchema.xml`, sem modificação
- Origem: https://github.com/MediaArea/MediaConch_SourceCode/blob/master/Source/Resource/schema/MatroskaSchema.xml
- Baixado em: 2026-12-07
- SHA-256: `00384138d5dacb218c5f74109ca941f9ba2dd39239085bdec0b6698eb19dcad4`
- Licença: BSD-2-Clause, Copyright (c) MediaArea.net SARL

Dele é gerada a tabela de elementos `crates/vfsa-core/src/ebml_schema.rs`:

    python -I tools/gerar_ebml.py third_party/mediaconch/MatroskaSchema.xml > crates/vfsa-core/src/ebml_schema.rs
