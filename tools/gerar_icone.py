"""Gera a arte do VFSA (assets/vfsa.png, vfsa-256.png, vfsa.ico).

A imagem resume o que o programa faz: as barras são os nós da estrutura de um
arquivo, aninhados como na árvore, e a lupa marca o exame de um deles.
Uso: python tools/gerar_icone.py   (requer Pillow)
"""
from pathlib import Path
from PIL import Image, ImageDraw

S = 2048  # desenho ampliado; reduzido depois para suavizar as bordas
FUNDO_A, FUNDO_B = (16, 27, 46), (24, 52, 86)
BARRAS = [  # (recuo, largura, cor) em frações do lado
    (0.17, 0.66, (79, 195, 247)),
    (0.26, 0.42, (77, 208, 182)),
    (0.26, 0.57, (255, 183, 77)),
    (0.35, 0.30, (240, 98, 110)),
    (0.17, 0.50, (149, 164, 190)),
]


def arte() -> Image.Image:
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    # Fundo em degradê vertical, recortado em quadrado de cantos arredondados.
    grad = Image.new("RGBA", (S, S))
    g = ImageDraw.Draw(grad)
    for y in range(S):
        t = y / (S - 1)
        g.line([(0, y), (S, y)], fill=tuple(round(a + (b - a) * t) for a, b in zip(FUNDO_A, FUNDO_B)) + (255,))
    mascara = Image.new("L", (S, S), 0)
    ImageDraw.Draw(mascara).rounded_rectangle([S * 0.03, S * 0.03, S * 0.97, S * 0.97], radius=S * 0.2, fill=255)
    img.paste(grad, (0, 0), mascara)
    d = ImageDraw.Draw(img)

    # Barras: os nós da estrutura, com o recuo indicando o aninhamento.
    alt, passo, topo = S * 0.085, S * 0.135, S * 0.17
    for i, (x, w, cor) in enumerate(BARRAS):
        y = topo + i * passo
        d.rounded_rectangle([S * x, y, S * (x + w), y + alt], radius=alt * 0.32, fill=cor + (255,))

    # Lupa sobre o canto inferior direito.
    cx, cy, r, esp = S * 0.615, S * 0.60, S * 0.185, S * 0.05
    # Cabo.
    k = 0.7071
    x0, y0 = cx + (r + esp * 0.2) * k, cy + (r + esp * 0.2) * k
    x1, y1 = cx + (r + S * 0.17) * k, cy + (r + S * 0.17) * k
    d.line([(x0, y0), (x1, y1)], fill=(245, 247, 250, 255), width=round(S * 0.075))
    d.ellipse([x1 - S * 0.0375, y1 - S * 0.0375, x1 + S * 0.0375, y1 + S * 0.0375], fill=(245, 247, 250, 255))
    # Lente: escurece o fundo e realça o trecho examinado.
    lente = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    ld = ImageDraw.Draw(lente)
    ld.ellipse([cx - r, cy - r, cx + r, cy + r], fill=(10, 18, 32, 215))
    img.alpha_composite(lente)
    d = ImageDraw.Draw(img)
    for dy, w, cor in [(-0.07, 0.20, (255, 183, 77)), (0.0, 0.13, (240, 98, 110)), (0.07, 0.17, (255, 255, 255))]:
        y = cy + S * dy - S * 0.022
        d.rounded_rectangle([cx - S * 0.10, y, cx - S * 0.10 + S * w, y + S * 0.044], radius=S * 0.014, fill=cor + (255,))
    d.ellipse([cx - r, cy - r, cx + r, cy + r], outline=(245, 247, 250, 255), width=round(esp))
    return img


def main() -> None:
    saida = Path(__file__).resolve().parent.parent / "assets"
    saida.mkdir(exist_ok=True)
    base = arte()
    base.resize((512, 512), Image.LANCZOS).save(saida / "vfsa.png")
    base.resize((256, 256), Image.LANCZOS).save(saida / "vfsa-256.png")
    base.resize((256, 256), Image.LANCZOS).save(saida / "vfsa.ico", sizes=[(n, n) for n in (16, 24, 32, 48, 64, 128, 256)])


if __name__ == "__main__":
    main()
