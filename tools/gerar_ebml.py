"""Gera a tabela de elementos EBML/Matroska a partir do esquema do MediaConch.
Uso: python -I tools/gerar_ebml.py third_party/mediaconch/MatroskaSchema.xml > crates/vfsa-core/src/ebml_schema.rs
"""
import sys
import xml.etree.ElementTree as ET

TIPOS = {"master": "Master", "uinteger": "UInt", "integer": "Int", "float": "Float", "string": "Str",
         "utf-8": "Utf8", "date": "Date", "binary": "Binary"}
# Elementos que podem aparecer em qualquer master.
GLOBAIS = {0xEC, 0xBF}

linhas, vistos = [], set()

def visita(el, pai):
    ident = int(el.get("id"), 16)
    if ident not in vistos:
        vistos.add(ident)
        pai_id = 0 if ident in GLOBAIS else pai
        linhas.append((ident, el.get("name"), TIPOS[el.get("type")], pai_id))
    for filho in el.findall("element"):
        visita(filho, ident)

for raiz in ET.parse(sys.argv[1]).getroot().findall("element"):
    visita(raiz, 0)
linhas.sort()

out = sys.stdout
out.reconfigure(encoding="utf-8", newline="\n")
out.write("""//! GERADO por tools/gerar_ebml.py a partir de third_party/mediaconch/MatroskaSchema.xml
//! (MediaConch, BSD-2-Clause, Copyright (c) MediaArea.net SARL). Não editar à mão.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tipo {
    Master,
    UInt,
    Int,
    Float,
    Str,
    Utf8,
    Date,
    Binary,
}

/// (id com os bits de marcação, nome, tipo, id do pai; 0 = raiz ou elemento global).
/// Ordenada por id, para busca binária.
pub const ELEMENTOS: &[(u32, &str, Tipo, u32)] = &[
""")
for ident, nome, tipo, pai in linhas:
    out.write(f'    (0x{ident:X}, "{nome}", Tipo::{tipo}, 0x{pai:X}),\n')
out.write("];\n")
