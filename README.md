<p align="center"><img src="assets/vfsa.png" width="128" alt="Ícone do VFSA"></p>

# VFSA — analisador forense de estrutura de arquivos de mídia

O VFSA mostra a estrutura interna de arquivos de vídeo, áudio e imagem, byte a byte, e aplica perfis de verificação que apontam defeitos de integridade e indícios de edição ou reprocessamento. É voltado ao perito criminal: trabalha em lote, registra hashes e auditoria, e gera laudo.

A ideia de verificar arquivos por políticas vem do [MediaConch](https://github.com/MediaArea/MediaConch_SourceCode); a disposição da interface, em painéis sincronizados, é inspirada no Elecard Stream Analyzer.

> **Versão de teste.** Os leitores e os perfis foram conferidos com um conjunto pequeno de arquivos reais de acervos públicos (dois DAV, 35 fotos com Exif de 20 câmeras e nove originais de câmeras e celulares) e com arquivos gerados pelo FFmpeg. Isso é pouco: aparelhos recentes e programas de edição específicos ainda não foram testados, e o leitor de gravações Hikvision nunca viu um arquivo real. Um indício apontado pelo programa é um ponto a examinar, não uma conclusão, e a ausência de indícios não demonstra que um arquivo é original.

## O que ele faz

- **Estrutura detalhada:** árvore de nós (caixas, chunks, páginas, elementos, pacotes, quadros) com o offset e o tamanho de cada nó e de cada campo.
- **Painéis sincronizados:** Explorador, Estrutura, Propriedades, Hex, Perfis, MediaInfo, Quadros, Gráficos, Comparar, Linha do tempo, Mensagens e Anotações. Selecionar em um painel leva os outros ao mesmo ponto do arquivo.
- **Perfis de verificação:** regras em YAML avaliadas sobre a estrutura e sobre os metadados do MediaInfo. Cada regra termina em *Sem achado*, *Observação*, *Indício*, *Falha* ou *Não avaliada*, com o valor encontrado e o offset.
- **Editor de perfis:** criação e edição de regras sem escrever YAML, com prévia ao vivo sobre o arquivo aberto e validação; regras podem ser criadas a partir de um campo ou nó selecionado.
- **Lote e caso:** análise de pastas inteiras em paralelo, gravada em um caso (SQLite) com log de auditoria; tabela comparativa exportável em CSV, marcação de itens duplicados (mesmo SHA-256) e comparação de um item com o grupo de mesma estrutura.
- **Reconferência de hashes:** recalcula os hashes dos itens do caso ao fim do exame e aponta o que está íntegro, alterado ou ausente.
- **Hashes:** SHA-512, SHA-256 e MD5 de cada arquivo.
- **Assinaturas de origem:** comparação da estrutura de um arquivo com a de arquivos de origem conhecida. É uma medida de proximidade, não uma identificação.
- **Comparação de dois arquivos:** nós presentes só em um deles, nós em posição diferente e campos com valores diferentes.
- **Gráficos:** evolução de uma grandeza (tempo, número do quadro, tamanho) ao longo do arquivo, para evidenciar saltos e regressões.
- **Quadros e GOP:** tipos de quadro I/P/B de H.264/H.265, padrão de GOP predominante e GOPs fora do padrão, com exportação em CSV.
- **Linha do tempo:** datas declaradas no arquivo e do sistema de arquivos, com a referência de fuso e as incoerências entre elas, apontadas com cautela.
- **Credenciais de conteúdo (C2PA):** em JPEG e MP4/MOV, mostra o manifesto e valida, sem acesso à rede, a assinatura e o vínculo com o conteúdo (SDK c2pa-rs); não usa lista de confiança.
- **Datas de gravação AVCHD e TDT/TOT** em MPEG-TS, na linha do tempo.
- **Extração:** grava os bytes de um nó ou intervalo, recupera quadros H.264/H.265 que o índice do MP4/MOV não referencia e exporta a trilha de vídeo, sempre fora da pasta do arquivo analisado.
- **Anotações:** marcação de trechos com observação do perito, gravadas no caso ou em arquivo.
- **Laudo:** relatório em HTML pronto para A4, com PDF e DOCX opcionais; escolha de itens (com aviso de relatório parcial), trecho hexadecimal das anotações e figuras da aba Gráficos.

Os arquivos analisados são sempre abertos somente para leitura. O programa não grava nada na pasta da evidência por conta própria.

## Formatos com leitura estrutural

| Formato | Extensões | O que é detalhado |
|---|---|---|
| ISO-BMFF / QuickTime | `.mp4` `.mov` `.3gp` `.m4a` | Caixas e campos; amostras dentro do `mdat`, inclusive em arquivos fragmentados; unidades NAL de H.264/H.265; credenciais C2PA |
| HEIC / HEIF / AVIF | `.heic` `.heif` `.avif` | Caixas, itens (`iinf`, `iloc`), propriedades, Exif do item |
| RIFF | `.wav` `.avi` | Chunks, formato de áudio, cabeçalhos AVI, lista INFO, Broadcast Wave, RF64 |
| Ogg | `.ogg` `.opus` `.oga` | Páginas com CRC conferido, identificação do codec, comentários |
| Matroska | `.mkv` `.mka` `.webm` | Elementos conforme o esquema Matroska, CRC-32, unidades NAL dos blocos de vídeo |
| MPEG-TS | `.ts` `.m2ts` `.mts` | Tabelas PAT/PMT/SDT, início de cada unidade PES com PTS/DTS; todos os pacotes são conferidos |
| MP3 | `.mp3` `.mp2` | Etiquetas ID3, quadros, cabeçalho Xing/Info/LAME |
| AAC bruto (ADTS) | `.aac` | Quadros com perfil, taxa de amostragem e canais; ID3 |
| FLAC | `.flac` | Blocos de metadados, quadros com CRC-8 e CRC-16 conferidos |
| AMR | `.amr` | Marca (narrowband/wideband) e quadros por tipo |
| JPEG | `.jpg` `.jpeg` | Segmentos, tabelas de quantização (com qualidade IJG estimada), Exif, XMP, credenciais C2PA |
| PNG | `.png` | Chunks com CRC-32 conferido, textos, hora da última modificação |
| DAV (Dahua) | `.dav` | Quadros com canal, número, data/hora do gravador; unidades NAL |
| MPEG-PS e Hikvision | `.mpg` `.vob` `.ps`, gravações com cabeçalho `IMKH` | Pacotes com o relógio SCR, PES com PTS/DTS, unidades NAL |
| H.264/H.265 elementar | `.264` `.h264` `.265` `.hevc` | Unidades NAL |

Em formatos não reconhecidos, o programa procura vídeo H.264/H.265 embutido (comum em arquivos proprietários de gravadores) e lista as unidades NAL que encontrar; os cabeçalhos do contêiner entre elas não são interpretados. Quando não há vídeo embutido, informa o tipo do arquivo se a assinatura inicial for conhecida (ASF, ZIP e outros). Em qualquer caso ficam disponíveis o painel Hex e os metadados do MediaInfo.

## Instalação

Baixe o instalador na página de [Releases](https://github.com/demusis/vfsa/releases) e confira o SHA-256 ou o SHA-512 informado nas notas.

- Windows 11, 64 bits.
- Instala para o usuário atual, sem exigir administrador.
- O instalador não é assinado digitalmente; o Windows pode exibir o aviso do SmartScreen.
- A MediaInfoLib oficial é instalada junto e é carregada apenas da pasta do programa.

## Uso

### Interface gráfica

Abra o VFSA e use **Abrir arquivo…**, ou arraste arquivos para a janela. Os menus principais:

- **Arquivo:** abrir, salvar e carregar anotações.
- **Perfis:** ativar perfis embutidos, carregar perfis próprios (`.yaml`) ou políticas do MediaConch (`.xml`), e criar ou editar perfis no editor.
- **Caso:** criar ou abrir um caso, ver a auditoria, reconferir hashes, gerar o relatório. Com um caso aberto, a aba **Lote** recebe arquivos e pastas.
- **Ferramentas:** salvar bytes, recuperar quadros não referenciados e exportar a trilha de vídeo.
- **Assinaturas:** criar referências de origem a partir de arquivos conhecidos.

A busca da barra superior procura por nome de nó, valor de campo, texto nos bytes ou bytes em hexadecimal.

O menu **Ajuda** (ou `F1`) abre o guia de uso dentro do programa. O mesmo texto está em [`docs/ajuda.md`](docs/ajuda.md).

### Linha de comando

```
vfsa dump <arquivo> [--json] [--sem-campos]
vfsa verificar <arquivo>... [--perfil <arquivo>]... [--json] [--so-achados]
vfsa perfis
vfsa lote <arquivos e pastas>... --caso <pasta> [--recursivo] [--csv <arquivo>]
vfsa assinatura criar <nome> <arquivos de referência>...
vfsa assinatura listar
vfsa relatorio --caso <pasta> --saida <arquivo.html> [--pdf] [--docx] [--so-achados] [--trechos-hex] [--sobrescrever]
               [--itens <prefixos de SHA-256>] [--filtro <texto no caminho>]
vfsa comparar <arquivo A> <arquivo B> [--json]
vfsa regressao <pasta de amostras> --base <arquivo.json> [--gravar] [--recursivo]
vfsa extrair <arquivo> --offset <n> --tamanho <n> --saida <arquivo> [--json]
vfsa extrair <arquivo> --nao-referenciados --saida <arquivo.h264> [--json]
vfsa extrair <arquivo> --trilha [n] --saida <arquivo> [--json]
vfsa quadros <arquivo> [--json] [--csv <arquivo>]
vfsa caso reconferir --caso <pasta> [--json]
vfsa caso duplicados --caso <pasta>
vfsa caso datas --caso <pasta> [--csv <arquivo>]
vfsa datas <arquivo>...
```

`vfsa` sem argumentos mostra a ajuda completa. O comando `regressao` confere uma pasta de amostras com um instantâneo gravado antes, para verificar se uma versão nova do programa muda resultados sobre um acervo. O PDF do relatório é gerado pelo Microsoft Edge em modo sem janela.

## Perfis de verificação

O programa traz 21 perfis embutidos, em `crates/vfsa-rules/perfis/`: um de integridade para cada formato e um de indícios de edição para os formatos que registram o programa de gravação.

Um perfil é um arquivo YAML. Exemplo de regra:

```yaml
- nome: Listas de edição com mais de um segmento
  descricao: Listas de edição com vários segmentos indicam cortes ou reordenação aplicados sem recodificar.
  nivel: aviso
  se_passa: Nenhuma trilha tem lista de edição com mais de um segmento.
  se_falha: Ao menos uma trilha tem lista de edição com mais de um segmento.
  campo: "moov/trak/edts/elst@entry_count"
  operador: menor_igual
  valor: 1
```

O cabeçalho de `indicios-edicao-isobmff.yaml` descreve o formato completo: alvos (`campo`, `no`, `mediainfo`), operadores, `ordem`, `sem_diagnostico`, grupos `e`/`ou` e os curingas de caminho.

Diferenças em relação às políticas do MediaConch: uma regra que não pode ser avaliada fica como *Não avaliada*, com o motivo, em vez de passar ou falhar; as comparações são tipadas; e um perfil inválido é recusado ao carregar, com o nome da regra e a causa.

## Compilação

Requisitos:

- Rust (toolchain estável, testado com `x86_64-pc-windows-gnu`).
- Um compilador C no `PATH` (por exemplo o `gcc` do WinLibs), exigido pelo SQLite embutido.
- Inno Setup 6, apenas para gerar o instalador.

```
cargo build --release --workspace
cargo test --workspace
```

Para a MediaInfoLib ser encontrada, `MediaInfo.dll` precisa estar na pasta do executável; em compilações de desenvolvimento, a cópia em `third_party/mediainfo/` é usada automaticamente.

O instalador é gerado por:

```
powershell -ExecutionPolicy Bypass -File installer\build.ps1
```

O script compila, confere o SHA-256 da DLL do MediaInfo e grava o instalador em `dist\`.

## Organização do código

| Pasta | Conteúdo |
|---|---|
| `crates/vfsa-core` | Modelo de dados e leitores estruturais |
| `crates/vfsa-mediainfo` | Ligação com a MediaInfoLib |
| `crates/vfsa-rules` | Motor de regras, perfis embutidos, importador de políticas do MediaConch |
| `crates/vfsa-batch` | Lote, caso, hashes, assinaturas de origem |
| `crates/vfsa-report` | Relatório HTML/PDF |
| `crates/vfsa-cli` | Linha de comando |
| `crates/vfsa-gui` | Interface gráfica (egui) |
| `.github` | Integração contínua (compila e testa o projeto a cada alteração) |
| `docs` | Guia de uso, também embutido na janela de ajuda |
| `assets` | Ícone do programa (gerado por `tools/gerar_icone.py`) |
| `installer` | Script do Inno Setup e geração do instalador |
| `third_party` | MediaInfoLib e esquema Matroska, com origem e licença |

## Limitações conhecidas

- O formato DAV é proprietário; a leitura segue a interpretação conhecida por engenharia reversa. Foi conferida com dois arquivos reais; variantes de outros modelos de gravador podem diferir.
- O cabeçalho `IMKH` das gravações Hikvision é mostrado em bruto, sem interpretação, e o leitor não foi conferido com gravações reais desse fabricante.
- As listas de nomes de editores e conversores dos perfis são um ponto de partida e nunca serão completas; por isso cada perfil também mostra, como observação, o programa que o arquivo declara.
- Os pesos da similaridade estrutural (60% estrutura, 40% campos) não foram validados com acervo real.
- Em MP4/MOV, só as primeiras 300.000 amostras de um arquivo são detalhadas.
- Em H.265, o tipo de fatia (I/P/B) depende de o SPS e o PPS terem sido vistos no fluxo.
- A validação C2PA não usa lista de confiança e cobre só o manifesto ativo.
- Em MPEG-PS não são lidas datas internas (salvo o bloco MDPM do vídeo H.264).
- O esquema Matroska usado é anterior a alguns elementos recentes, que aparecem como desconhecidos.

## Licença e créditos

O VFSA é distribuído sob a licença MIT (ver `LICENSE`).

Componentes de terceiros, cada um sob a sua licença (lista completa em `THIRD_PARTY.md`):

- **MediaInfoLib**, de MediaArea.net SARL, BSD-2-Clause, distribuída sem modificação.
- **MediaConch**, de MediaArea.net SARL, BSD-2-Clause: o esquema Matroska, de onde é gerada a tabela de elementos, e o formato das políticas XML que o VFSA importa.
- Bibliotecas Rust, entre elas egui/eframe, egui_dock, egui_plot, rusqlite e minijinja.

A abordagem de assinaturas estruturais segue a literatura de análise de contêineres de vídeo, em especial Gloe et al. (2014), Iuliani et al. (2019) e Yang et al. (2020).
