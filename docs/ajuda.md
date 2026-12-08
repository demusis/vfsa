# Primeiros passos

O VFSA mostra **como um arquivo de mídia é por dentro**: cada parte que o compõe, onde ela começa, quanto ocupa e o que diz. Com isso, aplica **perfis de verificação** que apontam defeitos de integridade e indícios de edição ou reprocessamento.

> O programa aponta o que merece exame. Um indício não é uma conclusão, e a ausência de indícios não demonstra que o arquivo é original. A interpretação é sempre do perito.

## O que você precisa saber antes de começar

- **A evidência nunca é alterada.** Os arquivos são abertos somente para leitura, e o programa não grava nada na pasta deles por conta própria.
- **Um arquivo de mídia é um contêiner.** O vídeo e o áudio ficam guardados dentro de uma estrutura de "caixas" (ou chunks, páginas, elementos, pacotes, conforme o formato). Essa estrutura registra quem gravou, quando, em que ordem e de que modo. É nela que ficam os traços que o programa examina.
- **Offset** é a posição de um byte dentro do arquivo, contada a partir de zero. Tudo o que o programa mostra traz o offset, para que qualquer achado possa ser conferido em outro programa.

## Um exame em cinco passos

1. **Abra o arquivo.** Use `Abrir arquivo…`, o atalho `Ctrl+O`, ou arraste o arquivo para a janela.
2. **Olhe a aba Perfis.** Ela resume, regra por regra, o que foi verificado. Comece pelas linhas marcadas como **Falha** e **Indício**.
3. **Clique na regra.** O painel de detalhes mostra o que a regra examina, o critério, os valores encontrados e onde eles estão. Um clique no local leva os outros painéis àquele ponto do arquivo.
4. **Confira nos bytes.** O painel **Hex** destaca o trecho, e o painel **Propriedades** mostra os campos do nó.
5. **Anote o que for relevante.** Selecione os bytes, escreva uma observação e adicione a anotação. Ela pode ser salva no caso ou em arquivo, e entra no relatório.

## Um arquivo ou vários?

- Para **examinar um arquivo a fundo**, basta abri-lo.
- Para **triar muitos arquivos**, crie um caso (menu `Caso`) e use a aba **Lote**. Veja o tópico *Caso e análise em lote*.

# A janela e os painéis

A janela é dividida em painéis que podem ser arrastados, empilhados em abas e redimensionados. Todos mostram o **mesmo ponto do arquivo**: selecionar algo em um painel leva os demais a esse ponto.

Se a disposição ficar confusa, use `Janela > Restaurar layout`. No mesmo menu é possível mostrar ou ocultar cada painel.

## Explorador

Lista os arquivos abertos e, para o arquivo ativo, a **árvore de nós**. Cada nó é uma parte da estrutura do arquivo; os nós filhos estão contidos no nó pai. Os botões `Expandir tudo` e `Recolher tudo` ajudam a navegar em árvores grandes.

## Estrutura

Mostra os mesmos nós em uma lista corrida, na ordem em que aparecem no arquivo, com o offset e uma barra colorida por tipo de nó. Nós com erro ou aviso são marcados. É o painel mais prático para percorrer o arquivo do começo ao fim com as setas do teclado.

## Propriedades

Mostra o nó selecionado: caminho, offset, tamanho, tamanho do cabeçalho e a lista de campos, cada um com o valor e, quando há, uma nota explicativa (por exemplo, uma data convertida para formato legível). Clicar em um campo destaca os bytes dele no Hex.

## Hex

Mostra os bytes do arquivo em hexadecimal e em texto. O trecho correspondente ao nó ou ao campo selecionado fica destacado. É possível selecionar bytes com o mouse para anotá-los, e ir direto a um offset com `Ctrl+G`.

## Perfis

Mostra o resultado de cada regra dos perfis ativos. É o ponto de partida do exame. Veja o tópico *Perfis de verificação*.

## MediaInfo

Mostra os metadados obtidos pela biblioteca MediaInfoLib: formato, codec, duração, resolução, taxa de quadros, programa de gravação e muitos outros, separados por trilha. O campo de filtro procura por nome de campo ou por valor.

O MediaInfo e os leitores do VFSA são independentes. Quando os dois dizem coisas diferentes sobre o mesmo arquivo, isso também é informação.

## Mensagens

Lista os **diagnósticos**: o que os leitores encontraram de errado ou de incomum na estrutura (tamanhos inválidos, dados truncados, bytes que não pertencem a nenhuma parte, somas de verificação incorretas). Clicar em uma mensagem leva ao offset.

## Anotações

Lista os trechos marcados pelo perito, com a localização e a observação. Veja o tópico *Anotações*.

## Gráficos

Mostra a evolução de uma grandeza ao longo do arquivo. Veja o tópico *Gráficos*.

## Comparar

Mostra as diferenças de estrutura entre dois arquivos abertos. Veja o tópico *Comparar dois arquivos*.

## Lote

Mostra a tabela dos arquivos do caso. Veja o tópico *Caso e análise em lote*.

# Ler a estrutura de um arquivo

## Nós, campos e caminhos

- Um **nó** é uma parte do arquivo com começo e tamanho definidos. Conforme o formato, é uma caixa (MP4/MOV), um chunk (AVI/WAV), uma página (Ogg), um elemento (MKV), um pacote (MPEG-TS), um segmento (JPEG) ou um quadro (DAV, MP3).
- Um **campo** é um valor guardado dentro de um nó: um número, um texto, uma data.
- O **caminho** identifica um nó pela posição na árvore, com os nomes separados por barra. Por exemplo, `moov/trak[2]/mdia/mdhd` é o cabeçalho de mídia da segunda trilha de um MP4.

## Um exemplo: o arquivo MP4

Um MP4 gravado por uma câmera costuma ter esta estrutura no primeiro nível:

- `ftyp`: a "identidade" do arquivo, com a marca principal e as marcas compatíveis.
- `mdat`: os dados de mídia, isto é, os quadros de vídeo e os blocos de áudio.
- `moov`: o índice. Diz quantas trilhas há, as datas de criação, a duração e onde está cada quadro dentro do `mdat`.

O VFSA usa o índice para localizar cada quadro e mostra os quadros como filhos do `mdat`. No vídeo H.264 e H.265, cada quadro é aberto em **unidades NAL**, que são as peças do fluxo de vídeo: parâmetros (`SPS`, `PPS`), quadros-chave (`IDR`) e fatias dos tipos I, P e B.

O que costuma interessar ao exame:

- **A ordem das caixas.** Câmeras normalmente gravam o `moov` depois do `mdat`, porque só conhecem o índice ao terminar a gravação. Programas de edição e de conversão costumam reescrever o arquivo com o `moov` na frente.
- **As datas** do `mvhd`, do `tkhd` e do `mdhd`, que devem ser coerentes entre si.
- **Os textos de identificação**: marca do `ftyp`, nomes dos manipuladores (`hdlr`), fabricante, modelo e programa de gravação (`udta`, `meta`).
- **Dados do `mdat` que o índice não referencia.** Aparecem quando um programa corta o vídeo reescrevendo só o índice e deixa os quadros antigos no arquivo.
- **Listas de edição** (`elst`) com mais de um segmento, que indicam corte ou reordenação sem recodificar.

## Formatos lidos

| Formato | Extensões | O que é detalhado |
|---|---|---|
| ISO-BMFF / QuickTime | `.mp4` `.mov` `.3gp` `.m4a` | Caixas e campos, quadros dentro do `mdat`, unidades NAL |
| RIFF | `.wav` `.avi` | Chunks, formato de áudio, cabeçalhos AVI, lista INFO, Broadcast Wave |
| Ogg | `.ogg` `.opus` `.oga` | Páginas com soma de verificação conferida, codec, comentários |
| Matroska | `.mkv` `.mka` `.webm` | Elementos conforme o esquema, CRC-32, unidades NAL |
| MPEG-TS | `.ts` `.m2ts` `.mts` | Tabelas PAT/PMT/SDT, unidades PES com PTS/DTS |
| MP3 | `.mp3` `.mp2` | Etiquetas ID3, quadros, cabeçalho Xing/Info/LAME |
| JPEG | `.jpg` `.jpeg` | Segmentos, tabelas de quantização, Exif, XMP |
| DAV (Dahua) | `.dav` | Quadros com canal, número e data/hora do gravador |
| MPEG-PS e Hikvision | `.mpg` `.vob` `.ps` | Pacotes com o relógio SCR, PES com PTS/DTS |
| H.264/H.265 bruto | `.264` `.h264` `.265` `.hevc` | Unidades NAL |

O formato é reconhecido pelo conteúdo, não pela extensão. Um arquivo com extensão trocada é lido pelo que ele é.

## Quando o formato não é reconhecido

Gravadores de CFTV costumam usar formatos proprietários. Nesses casos o programa procura **vídeo H.264 ou H.265 embutido** e lista as unidades NAL que encontrar. Os cabeçalhos do contêiner entre elas não são interpretados.

Quando não há vídeo embutido, o programa informa o tipo do arquivo se reconhecer a assinatura inicial (PNG, FLAC, ZIP e outros). Em qualquer caso, o Hex e o MediaInfo continuam disponíveis.

# Perfis de verificação

Um **perfil** é um conjunto de regras. Cada regra examina um ponto da estrutura ou dos metadados e termina em um estado.

## Os estados

| Estado | O que significa | O que fazer |
|---|---|---|
| **Sem achado** | A regra foi avaliada e não encontrou nada. | Nada. Não é atestado de originalidade. |
| **Observação** | Informação relevante, sem juízo. Por exemplo, o programa que o arquivo declara. | Ler e levar em conta. |
| **Indício** | Há um traço compatível com edição ou reprocessamento. | Examinar. Aparelhos e aplicativos legítimos também deixam esses traços. |
| **Falha** | Há um defeito de integridade: a estrutura está incoerente ou danificada. | Examinar. Pode ser corrupção, gravação interrompida ou adulteração. |
| **Não avaliada** | A regra não pôde ser aplicada, e o motivo é informado. | Verificar o motivo. Não conta a favor nem contra. |

## Como ler uma regra

Selecione uma linha na aba Perfis. O painel de detalhes mostra:

- **O que esta regra examina**: a explicação, em palavras, do que se espera de um arquivo gravado diretamente por um equipamento.
- **Critério**: o teste aplicado.
- **Resultado**: a frase que resume o que foi encontrado.
- **Valores examinados**: cada valor lido do arquivo, com o caminho do nó e o campo. Clique em um deles para ir ao local.

O filtro de estados, no alto da aba, permite mostrar só o que interessa (por exemplo, só Indício e Falha).

## Perfis embutidos

O programa traz 15 perfis. Há dois tipos:

- **Integridade**, um para cada formato: verifica se a estrutura é coerente (tamanhos, índices, somas de verificação, dados sobrando ou faltando).
- **Indícios de edição ou reprocessamento**, para os formatos que registram o programa de gravação: procura nomes de editores e conversores, ordem incomum das partes, datas incoerentes e outros traços.

Cada perfil só é aplicado aos arquivos do formato a que se destina. No menu `Perfis`, marque ou desmarque os perfis ativos.

## Sobre as listas de programas

As regras que procuram editores e conversores usam listas de nomes conhecidos. Essas listas nunca serão completas. Por isso cada perfil também mostra, como **Observação**, o programa que o arquivo declara, mesmo quando ele não está na lista. Leia sempre essa observação.

## Perfis próprios

Use `Perfis > Carregar perfil…` para carregar:

- perfis do VFSA, em arquivo `.yaml`;
- políticas do MediaConch, em arquivo `.xml`, que são convertidas ao carregar.

Um perfil com erro é recusado, com o nome da regra e a causa. Exemplo de regra:

```
- nome: Listas de edição com mais de um segmento
  descricao: Vários segmentos indicam cortes ou reordenação sem recodificar.
  nivel: aviso
  se_passa: Nenhuma trilha tem lista de edição com mais de um segmento.
  se_falha: Ao menos uma trilha tem lista de edição com mais de um segmento.
  campo: "moov/trak/edts/elst@entry_count"
  operador: menor_igual
  valor: 1
```

Os alvos possíveis são `campo` (um campo de um nó, na forma `caminho@campo`), `no` (a existência de um nó) e `mediainfo` (um valor do MediaInfo, na forma `Video[1].Height`). Nos caminhos, `trak` vale para todas as trilhas, `trak[2]` só para a segunda, `*` para qualquer nome e `**` para qualquer número de níveis. A descrição completa do formato está no cabeçalho do perfil `indicios-edicao-isobmff.yaml`, no repositório do projeto.

# Busca e navegação

## A barra de busca

A busca da barra superior tem quatro modos:

| Modo | O que procura | Exemplo |
|---|---|---|
| **Nome de nó** | Nós pelo nome | `stsd` |
| **Valor de campo** | Texto em valores e notas de campos | `Lavf` |
| **Texto nos bytes** | Um texto em qualquer lugar do arquivo, mesmo fora da estrutura lida | `Photoshop` |
| **Bytes em hex** | Uma sequência de bytes | `00 00 00 01 67` |

Depois de buscar, `F3` vai à próxima ocorrência e `Shift+F3` à anterior.

Use **Texto nos bytes** quando suspeitar de um nome de programa que não aparece nos campos: ele encontra o texto ainda que esteja em uma área que o leitor não interpreta.

## Buscas salvas

O menu `Salvas`, ao lado da busca, guarda consultas para reutilizar. O programa já traz algumas; a consulta atual pode ser salva com um nome.

## Ir para um offset

`Ctrl+G` leva o cursor ao campo de offset. Digite a posição em decimal ou em hexadecimal (com o prefixo `0x`) e confirme com `Enter`.

Em `Exibir > Offsets`, escolha se as posições aparecem em hexadecimal ou em decimal.

# Anotações

Uma anotação marca um trecho de bytes e guarda uma observação do perito sobre ele.

## Criar

1. Selecione o trecho: clique em um nó ou campo, ou arraste o mouse sobre os bytes no Hex.
2. Escreva a observação no campo do painel Anotações (é opcional).
3. Clique em `Anotar seleção`, no painel Anotações ou no painel Hex.

Cada anotação registra o intervalo de bytes, o **local** (o nó a que os bytes pertencem) e a **observação**. Clicar em uma anotação volta ao trecho.

## Salvar e carregar

- **Com um caso aberto**, `Ctrl+S` guarda as anotações no caso. Elas entram no relatório.
- **Sem caso**, `Ctrl+S` salva em um arquivo `.json`, em pasta de sua escolha.

O arquivo de anotações registra o hash da evidência. Ao carregar anotações feitas para outro arquivo, o programa avisa antes de aplicá-las.

> As anotações nunca são gravadas na pasta da evidência por iniciativa do programa. Escolha uma pasta de trabalho.

# Caso e análise em lote

Um **caso** é uma pasta, escolhida por você, que guarda o resultado da análise de muitos arquivos: hashes, metadados, resultados dos perfis, anotações e o registro de auditoria. Os arquivos analisados continuam onde estão; o caso guarda só os resultados.

## Criar um caso

1. `Caso > Novo caso…`
2. Informe o nome, o número, o perito e a pasta. Nela será criado o arquivo `caso.sqlite`.
3. Abra a aba **Lote**.

Use uma pasta fora da mídia examinada.

## Incluir arquivos

Use `Adicionar arquivos…` ou `Adicionar pasta…`, ou arraste arquivos e pastas para a aba Lote. A opção `incluir subpastas` percorre as pastas internas. A análise roda em paralelo e pode ser cancelada.

Para cada arquivo são calculados os hashes **SHA-512**, **SHA-256** e **MD5**, lida a estrutura, consultado o MediaInfo e aplicados os perfis ativos. Um arquivo já analisado com a mesma versão do programa e dos perfis não é analisado de novo.

## A tabela

- **Colunas**: escolha quais metadados aparecem.
- **Filtro**: procura em qualquer coluna, nos hashes e no caminho.
- **Ordenação**: clique no cabeçalho de uma coluna.
- **Agrupar por estrutura**: junta os arquivos de estrutura igual e dá a eles um fundo comum. Arquivos gravados pelo mesmo equipamento, com a mesma configuração, tendem a cair no mesmo grupo. Um arquivo que destoa do grupo merece exame.
- **Abrir no analisador**: abre o arquivo da linha nos painéis de exame.

A tabela pode ser exportada em **CSV**. A exportação fica registrada na auditoria.

## Auditoria

`Caso > Ver auditoria…` mostra o registro de tudo o que foi feito no caso, com data e hora: criação, arquivos incluídos e removidos, exportações, relatórios. Remover um item do caso não toca no arquivo em disco, e a remoção fica registrada.

# Assinaturas de origem

Arquivos gravados pelo mesmo modelo de equipamento, com a mesma configuração, costumam ter a mesma estrutura: as mesmas partes, na mesma ordem, com os mesmos valores de identificação. A **assinatura estrutural** resume essa estrutura.

## Criar uma referência

1. Reúna arquivos de **origem conhecida**: mesmo equipamento ou programa, mesma configuração.
2. `Assinaturas > Criar referência a partir de arquivos…`
3. Dê um nome e uma descrição.

Com mais de um exemplar, o programa informa a consistência entre eles. Exemplares pouco parecidos entre si indicam que a referência mistura configurações diferentes.

## Usar

Na análise em lote, cada arquivo é comparado com as referências do mesmo formato, e a tabela mostra as mais próximas com o grau de similaridade.

> A similaridade é uma medida de proximidade estrutural. Ela não identifica a origem por si só: equipamentos diferentes podem usar o mesmo componente de gravação, e um programa pode imitar a estrutura de outro.

O programa não traz uma biblioteca de marcas e modelos. Ela é construída com o seu acervo.

# Comparar dois arquivos

A aba **Comparar** mostra o que distingue dois arquivos abertos. O arquivo ativo é o **A**; o outro, escolhido em `Comparar com:`, é o **B**.

## O que é apontado

- Nós presentes **só em A** ou **só em B**.
- Nós presentes nos dois, em **posição diferente** (por exemplo, o `moov` antes ou depois do `mdat`).
- **Campos com valores diferentes**, e campos presentes só em um dos arquivos.
- Em níveis repetitivos (quadros, páginas, pacotes), a diferença de **contagem** por tipo de nó. Só os primeiros nós, onde ficam os cabeçalhos, são comparados um a um.

O filtro procura por caminho, campo ou valor. As linhas exibidas podem ser exportadas em CSV.

## Quando usar

- Comparar um arquivo questionado com um **arquivo de referência** gravado pelo mesmo equipamento.
- Comparar **duas versões** do mesmo material, para localizar o que mudou.

# Gráficos

A aba **Gráficos** plota uma grandeza ao longo do arquivo. Serve para ver de relance o que a leitura nó a nó esconde.

## Como montar

1. Em `Nó:`, escolha o tipo de nó (por exemplo, os quadros de vídeo).
2. Em `Grandeza:`, escolha o que plotar: um campo numérico, o tamanho do nó ou o intervalo até o nó seguinte.
3. Em `Eixo X:`, escolha a ordem ou o offset.

## O que procurar

- **Tempo que anda para trás ou salta.** Marque `Diferença entre consecutivos`: o gráfico passa a mostrar a variação de um nó para o seguinte, e cortes e emendas aparecem como picos.
- **Numeração de quadros com falhas.** Em gravações de CFTV, o número do quadro deve crescer de um em um.
- **Mudança brusca de tamanho dos quadros**, que pode indicar troca de codificação no meio do arquivo.

Os botões de diferenças negativas e de diferenças muito acima da mediana levam à próxima ocorrência. Clicar em um ponto do gráfico seleciona o nó.

# Relatório

`Caso > Gerar relatório…` produz um relatório em **HTML**, pronto para impressão em A4, e opcionalmente em **PDF**.

## Conteúdo

- Identificação do caso e do perito.
- Versões do programa, dos perfis e do MediaInfo.
- Para cada arquivo: hashes, metadados e o resultado de cada regra, com os valores encontrados e os offsets.
- Anotações do perito.
- Registro de auditoria.

A opção `Somente achados` omite as regras sem achado, para um relatório mais curto. O PDF é gerado pelo Microsoft Edge, sem abrir janela, e leva alguns segundos.

# Linha de comando

O instalador inclui o programa `vfsa`, para uso em scripts e em lotes grandes.

```
vfsa dump <arquivo> [--json] [--sem-campos]
vfsa verificar <arquivo>... [--perfil <arquivo>]... [--json] [--so-achados]
vfsa perfis
vfsa lote <arquivos e pastas>... --caso <pasta> [--recursivo] [--csv <arquivo>]
vfsa assinatura criar <nome> <arquivos de referência>...
vfsa assinatura listar
vfsa relatorio --caso <pasta> --saida <arquivo.html> [--pdf] [--so-achados]
vfsa comparar <arquivo A> <arquivo B> [--json]
```

- `dump` mostra a estrutura lida.
- `verificar` aplica os perfis e mostra o resultado de cada regra.
- `lote` analisa arquivos e pastas e grava em um caso, que pode depois ser aberto na interface.

`vfsa` sem argumentos mostra a ajuda completa.

# Atalhos de teclado

| Atalho | Ação |
|---|---|
| `F1` | Abrir esta ajuda |
| `Ctrl+O` | Abrir arquivo |
| `Ctrl+S` | Salvar as anotações (no caso, se houver um aberto) |
| `Ctrl+F` | Ir para o campo de busca |
| `F3` | Próxima ocorrência da busca |
| `Shift+F3` | Ocorrência anterior |
| `Ctrl+G` | Ir para um offset |
| Setas para cima e para baixo | Nó anterior e seguinte |
| `Page Up` e `Page Down` | Avançar e recuar vários nós |
| `Esc` | Fechar a janela de diálogo |

# Limites e cuidados

## Sobre os resultados

- O programa foi conferido com um conjunto **pequeno** de arquivos reais. Aparelhos recentes e programas de edição específicos ainda não foram testados.
- **Indício não é conclusão.** Aplicativos de mensagens, serviços de nuvem e os próprios aparelhos reprocessam arquivos sem que haja adulteração de conteúdo.
- **Ausência de indício não é prova de originalidade.** Uma edição feita com cuidado pode reproduzir a estrutura de um original.
- Os metadados são **declarações do arquivo**. Datas, nomes de programa e de equipamento podem ser alterados.

## Limitações conhecidas

- O formato DAV é proprietário, e a leitura segue a interpretação obtida por engenharia reversa. Outros modelos de gravador podem diferir.
- O leitor de gravações Hikvision não foi conferido com gravações reais desse fabricante.
- Em MP4/MOV, só as primeiras 300.000 amostras de um arquivo são detalhadas.
- Em MPEG-TS, só aparecem as unidades NAL que começam no primeiro pacote de cada quadro.
- Em H.265, o tipo de fatia (I, P ou B) não é identificado.

## Boas práticas

- Trabalhe sobre **cópia** da evidência, com o hash conferido.
- Guarde o caso e as anotações em pasta de trabalho, **fora** da mídia examinada.
- Registre no laudo a **versão** do programa e dos perfis, que constam do relatório.
- Confirme os achados relevantes por outro meio. O offset informado permite a conferência em qualquer editor hexadecimal.

# Sobre o VFSA

O VFSA é um programa livre, distribuído sob a licença MIT. O código-fonte e as novas versões estão em `https://github.com/demusis/vfsa`.

A ideia de verificar arquivos por políticas vem do MediaConch, e a disposição em painéis sincronizados é inspirada no Elecard Stream Analyzer.

## Componentes de terceiros

- **MediaInfoLib**, de MediaArea.net SARL, licença BSD-2-Clause, distribuída sem modificação.
- **MediaConch**, de MediaArea.net SARL, licença BSD-2-Clause: o esquema Matroska e o formato das políticas que o VFSA importa.
- Bibliotecas Rust, entre elas egui, rusqlite e minijinja.

A lista completa, com as licenças, está no arquivo `THIRD_PARTY.md`, instalado junto com o programa.
