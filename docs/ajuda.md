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

Se estiver trabalhando em um caso, **reconfira os hashes ao fim do exame** (`Caso > Reconferir hashes…`). Veja o tópico *Caso e análise em lote*.

## Um arquivo ou vários?

- Para **examinar um arquivo a fundo**, basta abri-lo.
- Para **triar muitos arquivos**, crie um caso (menu `Caso`) e use a aba **Lote**. Veja o tópico *Caso e análise em lote*.

# A janela e os painéis

A janela é dividida em painéis que podem ser arrastados, empilhados em abas e redimensionados. Todos mostram o **mesmo ponto do arquivo**: selecionar algo em um painel leva os demais a esse ponto.

Se a disposição ficar confusa, use `Janela > Restaurar layout`. No mesmo menu é possível mostrar ou ocultar cada painel.

## Explorador

Lista os arquivos abertos e, para o arquivo ativo, a **árvore de nós**. Cada nó é uma parte da estrutura do arquivo; os nós filhos estão contidos no nó pai. Os botões `Expandir tudo` e `Recolher tudo` ajudam a navegar em árvores grandes.

## Estrutura

Mostra os mesmos nós em uma lista corrida, na ordem em que aparecem no arquivo, com o offset e uma barra colorida por tipo de nó. Nós com erro ou aviso são marcados. É o painel mais prático para percorrer o arquivo do começo ao fim com as setas do teclado. Com o botão direito em um nó ou campo, `Salvar bytes do nó…` e `Salvar bytes do campo…` gravam esses bytes em um arquivo.

## Propriedades

Mostra o nó selecionado: caminho, offset, tamanho, tamanho do cabeçalho e a lista de campos, cada um com o valor e, quando há, uma nota explicativa (por exemplo, uma data convertida para formato legível). Clicar em um campo destaca os bytes dele no Hex.

O botão `Criar regra…`, acima da lista de campos, e o item `Criar regra a partir deste campo…`, no menu do botão direito sobre um campo, abrem o editor de perfis com uma regra já preenchida. Veja *Perfis próprios*.

## Hex

Mostra os bytes do arquivo em hexadecimal e em texto. O trecho correspondente ao nó ou ao campo selecionado fica destacado. É possível selecionar bytes com o mouse para anotá-los, e ir direto a um offset com `Ctrl+G`. Com o botão direito, `Salvar seleção/intervalo…` grava os bytes em um arquivo (veja *Extrair dados do arquivo*).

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

## Quadros

Mostra a sequência de quadros de vídeo H.264/H.265 e a estrutura de GOP. Veja o tópico *Quadros e GOP*.

## Comparar

Mostra as diferenças de estrutura entre dois arquivos abertos. Veja o tópico *Comparar dois arquivos*.

## Lote

Mostra a tabela dos arquivos do caso. Veja o tópico *Caso e análise em lote*.

## Linha do tempo

Mostra as datas que os arquivos declaram sobre si mesmos e as que vêm do sistema de arquivos, ordenadas. Veja o tópico *Linha do tempo*.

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
| ISO-BMFF / QuickTime | `.mp4` `.mov` `.3gp` `.m4a` | Caixas e campos, quadros dentro do `mdat`, unidades NAL, credenciais C2PA |
| HEIC / HEIF / AVIF | `.heic` `.heif` `.avif` | Caixas, itens (`iinf`, `iloc`), propriedades, Exif do item |
| RIFF | `.wav` `.avi` | Chunks, formato de áudio, cabeçalhos AVI, lista INFO, Broadcast Wave |
| Ogg | `.ogg` `.opus` `.oga` | Páginas com soma de verificação conferida, codec, comentários |
| Matroska | `.mkv` `.mka` `.webm` | Elementos conforme o esquema, CRC-32, unidades NAL |
| MPEG-TS | `.ts` `.m2ts` `.mts` | Tabelas PAT/PMT/SDT/TDT/TOT, unidades PES com PTS/DTS, data de gravação AVCHD |
| MP3 | `.mp3` `.mp2` | Etiquetas ID3, quadros, cabeçalho Xing/Info/LAME |
| AAC bruto (ADTS) | `.aac` | Quadros com perfil, taxa de amostragem e canais; ID3 |
| FLAC | `.flac` | Blocos de metadados, quadros com CRC-8 e CRC-16 conferidos |
| AMR | `.amr` | Marca (narrowband ou wideband) e quadros por tipo |
| JPEG | `.jpg` `.jpeg` | Segmentos, tabelas de quantização, Exif, XMP, credenciais C2PA |
| PNG | `.png` | Chunks com CRC-32 conferido, metadados de texto, hora da última modificação |
| DAV (Dahua) | `.dav` | Quadros com canal, número e data/hora do gravador |
| MPEG-PS e Hikvision | `.mpg` `.vob` `.ps` | Pacotes com o relógio SCR, PES com PTS/DTS |
| H.264/H.265 bruto | `.264` `.h264` `.265` `.hevc` | Unidades NAL |

O formato é reconhecido pelo conteúdo, não pela extensão. Um arquivo com extensão trocada é lido pelo que ele é.

## Formatos de imagem e de áudio

- **HEIC, HEIF e AVIF** usam a mesma estrutura de caixas do MP4. Nelas, a imagem é um **item**. O `iinf` lista os itens (imagem principal, miniatura, Exif, XMP), o `iloc` diz onde cada um está no arquivo, e as propriedades ficam em `ipco`, ligadas aos itens por uma tabela de associação (`ipma`). Os itens aparecem como filhos do `mdat` (ou do `idat`) e o Exif do item é aberto em campos, como em um JPEG. Se algum trecho localizado pelo `iloc` passa do fim do arquivo, o programa avisa: os dados da imagem estão incompletos ou o índice não corresponde ao arquivo.
- **PNG** é uma sequência de chunks, cada um com CRC-32. O programa confere todos. Os chunks de dados da imagem (`IDAT`) além de um limite são reunidos em um nó-resumo. Dados depois do chunk final (`IEND`) são apontados.
- **FLAC** tem blocos de metadados (o primeiro é o `STREAMINFO`) e quadros de áudio. Cada quadro é localizado pelo sincronismo e conferido pelo CRC-8 do cabeçalho e pelo CRC-16 do fim.
- **AMR** é um arquivo de marca de texto (`#!AMR` ou `#!AMR-WB`) seguida de quadros. O tamanho de cada quadro depende só do seu tipo, o que permite apontar quadros truncados, tipos reservados e preenchimento diferente de zero. Variantes multicanal são só reconhecidas.
- **AAC bruto (ADTS)** é uma sequência de quadros com cabeçalho próprio. Como o sincronismo é curto, o formato só é aceito quando três quadros seguidos são coerentes entre si. O programa aponta perda de sincronismo, quadros truncados e mudança de parâmetros no meio do arquivo.

No PNG e no FLAC há um limite de nós detalhados, para não gerar árvores gigantes. Passado o limite, a varredura continua, mas os nós restantes não são listados.

## Credenciais de conteúdo (C2PA)

Algumas câmeras, programas de edição e geradores de imagem gravam no arquivo um **manifesto C2PA** (as "credenciais de conteúdo"): um registro, assinado digitalmente, de quem gerou o conteúdo e de que ações foram feitas nele. O VFSA reconhece o manifesto em JPEG e em MP4/MOV, mostra que ele existe e lista o **gerador declarado**, as asserções e as ações que o manifesto informa. No perfil de indícios de edição, a regra "Credenciais de conteúdo (C2PA)" traz essas informações como observação.

O VFSA também **valida o manifesto ativo**, sem acesso à rede, com o SDK de código aberto da C2PA (c2pa-rs). O nó **Validação C2PA** mostra:

- **assinatura**: se a assinatura digital da declaração confere (não conferir indica manifesto modificado depois de assinado);
- **vínculo com o conteúdo**: se o hash registrado na assinatura confere com os bytes atuais (não conferir indica que o conteúdo mudou depois da assinatura: edição, recompressão, regravação de metadados ou corrupção);
- o assinante e o emissor do certificado, a data da assinatura, o gerador, as ações declaradas e os códigos de validação padronizados.

O perfil de indícios de edição (JPEG e MP4/MOV) traz regras para cada um desses pontos. Em arquivos sem credencial essas regras aparecem como "não avaliada".

> **Credencial válida não atesta a veracidade do conteúdo.** Mostra só que os bytes cobertos não mudaram desde a assinatura. O VFSA não usa lista de confiança de certificados: o nome do assinante é o declarado no próprio certificado e não foi confirmado, e qualquer pessoa pode gerar um certificado com qualquer nome. A ausência de manifesto é comum e nada prova. Só o manifesto ativo é validado; os manifestos dos ingredientes (arquivos de origem) não são. Em vídeos grandes, conferir o hash exige ler o arquivo inteiro e pode levar alguns segundos.

## Qualidade estimada do JPEG

Nas tabelas de quantização (DQT) de um JPEG, o programa mostra dois campos:

- **`qualidade_IJG`**: a qualidade que a tabela teria se fosse a tabela padrão da libjpeg (escala de 1 a 100) ajustada por esse número.
- **`tabela_padrao`**: `sim` quando a tabela é exatamente a padrão escalada; `não` quando é outra.

Tabelas exatas são comuns em programas baseados na libjpeg (editores, conversores, aplicativos que recomprimem), mas muitas câmeras também as usam. Tabelas próprias são comuns em câmeras e celulares. Por isso a regra "Qualidade estimada das tabelas de quantização" é só informativa: não é conclusiva em nenhum sentido. Compare com imagens de referência do aparelho que se alega.

## Quando o formato não é reconhecido

Gravadores de CFTV costumam usar formatos proprietários. Nesses casos o programa procura **vídeo H.264 ou H.265 embutido** e lista as unidades NAL que encontrar. Os cabeçalhos do contêiner entre elas não são interpretados.

Quando não há vídeo embutido, o programa informa o tipo do arquivo se reconhecer a assinatura inicial (ASF, ZIP e outros). Em qualquer caso, o Hex e o MediaInfo continuam disponíveis.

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

O programa traz 21 perfis. Há dois tipos:

- **Integridade**, um para cada formato: verifica se a estrutura é coerente (tamanhos, índices, somas de verificação, dados sobrando ou faltando).
- **Indícios de edição ou reprocessamento**, para os formatos que registram o programa de gravação: procura nomes de editores e conversores, ordem incomum das partes, datas incoerentes e outros traços.

Cada perfil só é aplicado aos arquivos do formato a que se destina. No menu `Perfis`, marque ou desmarque os perfis ativos.

## Sobre as listas de programas

As regras que procuram editores e conversores usam listas de nomes conhecidos. Essas listas nunca serão completas. Por isso cada perfil também mostra, como **Observação**, o programa que o arquivo declara, mesmo quando ele não está na lista. Leia sempre essa observação.

## Perfis próprios

O jeito mais simples de criar uma regra é o **editor de perfis**, que dispensa escrever YAML. O arquivo YAML escrito à mão, mais adiante, é a alternativa.

**Abrir o editor.** Use `Perfis > Novo perfil…` para começar um perfil vazio, `Perfis > Editar perfil` para abrir um perfil seu (`.yaml`) já carregado, ou `Perfis > Editar perfil > Duplicar para editar` para copiar qualquer perfil. Os perfis embutidos não podem ser alterados; a cópia pode.

**Partir de um achado.** No painel **Propriedades**, use `Criar regra a partir deste campo…` (botão direito sobre o campo) ou, no botão `Criar regra…`, `Criar regra: este nó deve existir` e `Criar regra: este nó não deve existir`. O editor abre com a regra já preenchida.

**Montar o perfil.** Na janela, a lista de regras fica à esquerda, o formulário da regra no centro e a **prévia ao vivo** à direita. A prévia avalia a regra contra o arquivo ativo a cada alteração e mostra o estado e os valores encontrados. Em arquivos muito grandes, ela é avaliada pelo botão `Avaliar`. Dê nome ao perfil, diga a que formatos ele se aplica (nenhum marcado vale para todos) e use `Nova regra`, `Novo grupo`, `Duplicar`, `Subir`, `Descer` e `Remover` para montar a lista. Um **grupo** reúne regras que valem juntas: todas devem passar, ou basta uma.

**Validar e salvar.** As regras com erro ficam marcadas em vermelho, com a causa; a validação é a mesma de quando se carrega um arquivo `.yaml`. Grave com `Salvar` ou `Salvar como…`, em `.yaml`. O perfil salvo entra na lista de perfis carregados, pronto para uso. O editor nunca grava na pasta do arquivo analisado.

> **Perfis do usuário são lembrados entre sessões.** O programa guarda o caminho de cada perfil carregado do disco e o relê do arquivo ao abrir; remover o perfil da lista faz com que deixe de ser lembrado. Se o arquivo tiver sido movido ou apagado, o programa avisa e o esquece. Um perfil criado no editor só é lembrado depois de salvo em arquivo.

**Pelo arquivo YAML.** Quem prefere escrever o perfil à mão pode editar um `.yaml` em qualquer editor de texto e carregá-lo com `Perfis > Carregar perfil…`. Também é possível carregar:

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
- **Duplicado**: coluna que indica itens de **conteúdo idêntico** (mesmo SHA-256) em caminhos diferentes. Passe o mouse sobre a célula para ver os caminhos. A caixa `Só duplicados` mostra apenas esses itens.
- **Abrir no analisador**: abre o arquivo da linha nos painéis de exame.
- **Comparar com o grupo…**: veja abaixo.

A tabela pode ser exportada em **CSV**. A exportação fica registrada na auditoria.

## Comparar com o grupo

`Comparar com o grupo…` compara um item com os demais de mesma origem presumida e mostra em que ele destoa. O **grupo** são os outros itens do caso com a mesma estrutura (o mesmo grupo estrutural). Se nenhum outro item tem a mesma estrutura, o grupo passa a ser o conjunto dos itens visíveis na tabela com o mesmo formato. Só os primeiros 50 membros são comparados, e os arquivos precisam ainda estar em disco.

O resultado lista as diferenças, primeiro as que aparecem frente a todos os membros, depois as parciais. Cada linha diz **"difere de N de M"**: a diferença aparece em N dos M membros comparados. O **valor de consenso** é o valor mais frequente no grupo, para você ver o que seria o normal ali. Um ponto em que os membros concordam entre si (homogêneo) e o item difere é o mais informativo.

> Uma diferença frente ao grupo é um ponto a conferir, não uma conclusão sobre a origem. O grupo pode ser heterogêneo, e uma configuração diferente do mesmo equipamento também deixa diferenças. O resultado pode ser exportado em CSV e fica registrado na auditoria.

## Reconferir hashes

Ao fim do exame, `Caso > Reconferir hashes…` recalcula os hashes de cada item do caso e compara com os guardados na análise. Serve para demonstrar que a evidência não mudou durante o trabalho. Os arquivos são lidos somente para leitura, a conferência pode ser cancelada, e o resultado fica registrado na auditoria.

Cada item termina em uma destas situações:

| Situação | O que significa |
|---|---|
| **íntegro** | Os hashes de agora são iguais aos guardados. |
| **hash diferente** | O conteúdo mudou desde a análise. A tabela mostra os SHA-256 e os tamanhos antes e depois, a data de modificação atual e quais hashes divergem. |
| **ausente** | O caminho não foi encontrado: o arquivo pode ter sido movido, renomeado ou removido. |
| **erro de leitura** | O arquivo existe, mas não pôde ser lido agora. A mensagem explica o motivo. |
| **sem hash guardado** | O arquivo não pôde ser lido na análise, então não há hash para conferir. |

Os itens que não estão íntegros podem ser exportados em CSV. Um hash diferente não diz por si só o que mudou nem quem mudou: a explicação (cópia incompleta, mídia com defeito, alteração) vem de outros elementos do exame.

## Auditoria

`Caso > Ver auditoria…` mostra o registro de tudo o que foi feito no caso, com data e hora: criação, arquivos incluídos e removidos, exportações, relatórios. Remover um item do caso não toca no arquivo em disco, e a remoção fica registrada.

# Linha do tempo

A aba **Linha do tempo** reúne as datas que o arquivo declara sobre si mesmo e as do sistema de arquivos, ordenadas, para você confrontá-las. Com um caso aberto, mostra as datas de todos os itens; sem caso, as do arquivo ativo. Acima da tabela há uma faixa gráfica, em que cada ponto é uma data. Clicar em um ponto leva à linha da tabela, e clicar em uma linha leva ao campo no arquivo.

## De onde vêm as datas

Só são lidos campos que os leitores já mostram na estrutura:

- **ISO-BMFF**: datas de criação e de modificação do filme (`mvhd`), da trilha (`tkhd`) e da mídia (`mdhd`), e metadados de data (por exemplo, `©day`).
- **Exif** (JPEG, HEIC): data de captura (`DateTimeOriginal`), de digitalização (`DateTimeDigitized`), com o fuso e as frações de segundo quando existem; data e hora do GPS.
- **XMP**: criação, modificação, data dos metadados e captura.
- **PNG**: última modificação (`tIME`) e o texto `Creation Time`.
- **MP3 e FLAC/Ogg**: datas das etiquetas ID3 e dos comentários Vorbis.
- **RIFF**: `IDIT`, `ICRD` e a data de origem do Broadcast Wave.
- **Matroska**: `DateUTC` do segmento.
- **DAV**: o relógio do gravador, lido de alguns quadros (o primeiro e outros escolhidos).
- **MPEG-TS**: em gravações de câmeras AVCHD (`.MTS`/`.M2TS` de Sony, Panasonic, Canon), a data e a hora de gravação que a câmera grava no vídeo H.264 (bloco MDPM), com fuso e horário de verão, no início e no fim da gravação; em transmissões de TV, o horário das tabelas TDT/TOT, a primeira e a última ocorrência. Esse horário é UTC no padrão europeu (DVB), mas hora local no ISDB (Japão e TV digital brasileira), e o arquivo não diz qual é: o VFSA o trata como hora local sem fuso. Em gravações muito longas, a "última" ocorrência é a última lida, que pode não ser a última do arquivo.
- **Sistema de arquivos**: criação e modificação do arquivo.

**MPEG-PS não tem datas lidas**, exceto se o vídeo H.264 embutido trouxer o bloco MDPM.

## Interna ou do sistema de arquivos

A coluna **Fonte** separa as duas. Uma data **interna** foi gravada dentro do arquivo, por quem o criou. Uma data do **sistema de arquivos** é a menos confiável: muda com cópias, com a extração de arquivos compactados e com ferramentas. A caixa `Ocultar datas do sistema de arquivos` tira essas linhas da tabela.

## UTC e hora local

Cada data traz a referência de fuso:

- **UTC**: instante absoluto (por exemplo, as datas do MP4 e do PNG, que são definidas em UTC).
- **Fuso declarado** (por exemplo, `UTC-03:00`): o arquivo diz o deslocamento. O programa converte para UTC.
- **Hora local, sem fuso**: o arquivo só guarda o relógio do aparelho (como no Exif sem `OffsetTime`). O programa a mostra **como se fosse UTC**, marcada como local. Só se compara com outras datas com a folga de um fuso (até 14 horas).

Campos com valor zero ou vazio aparecem como *não preenchida*. A caixa `Ocultar não preenchidas` os esconde.

## Incoerências e observações

O quadro **Incoerências e observações** separa o que merece conferência (marca `!`) do que é só informativo (marca `·`). São seis tipos:

- **Criação posterior à modificação**, no mesmo nó ou bloco de metadados. Pode vir de relógio ajustado entre gravações ou de regravação dos metadados. No sistema de arquivos é o comum em cópias, e então é só informativo.
- **Datas que deveriam coincidir e não coincidem** (por exemplo, criação do contêiner e captura no Exif; tolerância de 10 segundos). Há explicações técnicas: relógio do equipamento, regravação do contêiner, trilha acrescentada depois.
- **Data interna posterior à modificação no sistema de arquivos.** Em princípio o arquivo não declararia data posterior à sua última gravação. Explicações: relógio adiantado, fuso mal declarado, ou data do sistema de arquivos alterada por cópia (a fonte menos confiável).
- **Data no futuro**, posterior ao momento da análise: relógio desajustado ou valor gravado incorretamente.
- **Provável diferença de fuso**: duas datas diferem em um número inteiro de horas, sendo uma em hora local e outra com referência a UTC. É só informativo.
- **Campo não preenchido.** Muitos equipamentos e programas simplesmente não gravam o campo; por si só não indica alteração.

> Nenhuma incoerência de data indica, por si só, adulteração. Datas são declarações do arquivo e podem ser alteradas. Use-as para confrontar fontes e levantar perguntas.

A tabela e as incoerências podem ser filtradas por texto e exportadas em CSV (a exportação do caso fica registrada na auditoria). Itens analisados por uma versão anterior do programa não têm datas guardadas: reanalise-os pelo Lote.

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

# Quadros e GOP

A aba **Quadros** mostra a sequência dos quadros de vídeo H.264 e H.265 e a estrutura de GOP. Funciona em MP4/MOV, Matroska, MPEG-TS, MPEG-PS, DAV e fluxos elementares cujas unidades NAL foram detalhadas.

## Conceitos

- Os quadros são de três tipos: **I** (completo, não depende de outro; o quadro-chave `IDR` é um I especial), **P** (depende de quadros anteriores) e **B** (depende de anteriores e posteriores).
- **GOP** (grupo de quadros) é o trecho que vai de um quadro-chave (I ou IDR) até o seguinte. Um codificador costuma repetir o mesmo desenho de GOP, por exemplo `IPPPPPPP`.
- O **padrão predominante** é o desenho de GOP mais frequente no fluxo. A aba informa quantos GOPs completos o seguem. Sem esse padrão (menos de dois GOPs completos, ou nenhum desenho com mais da metade), nada é apontado.
- Um **GOP fora do padrão** é aquele que destoa do predominante.

## Como usar

- Em `Fluxo:`, escolha o fluxo de vídeo quando houver mais de um.
- A aba desenha os quadros em sequência. Use `+`, `−`, a roda do mouse e `Ajustar` para aproximar e afastar; uma faixa-resumo marca em laranja os GOPs fora do padrão. Escolher um quadro mostra seu tipo, offset, tamanho e GOP.
- O quadro abaixo do resumo conta quadros, GOPs e o padrão predominante, e avisa quando há quadros antes do primeiro quadro-chave (gravação iniciada no meio de um GOP ou trecho inicial removido) e quando o último GOP é mais curto (natural no fim de uma gravação).
- Em **GOPs fora do padrão**, `Anterior` e `Próximo` navegam entre eles. A tabela traz offset, GOP, quadros, tipos e o motivo.
- `Exportar CSV…` grava a sequência completa (tipo, offset, tamanho, GOP). A exportação entra na auditoria se há um caso aberto.

Cada GOP fora do padrão também gera, na aba **Mensagens**, o diagnóstico informativo `GOP-IRREGULAR`.

> GOP fora do padrão é compatível com corte ou emenda sem recodificação integral, mas também ocorre com detecção de mudança de cena no codificador, em gravadores de CFTV (eventos, troca de taxa) e em transmissões. É um ponto a examinar, não uma conclusão.

# Extrair dados do arquivo

O menu **Ferramentas** grava partes do arquivo analisado para exame em outros programas. A extração roda em segundo plano, e ao final o programa mostra o **SHA-256 da saída** e o resumo do que foi feito. Com um caso aberto, a extração fica registrada na auditoria.

Regras de segurança:

- O programa **recusa gravar na pasta do arquivo analisado ou em subpasta dela**, nem na pasta de itens do caso.
- A extração **não sobrescreve** arquivos que já existem.
- O arquivo analisado nunca é alterado.

## Salvar bytes

- Com o botão direito no painel **Estrutura**: `Salvar bytes do nó…` ou `Salvar bytes do campo…`.
- Com o botão direito no painel **Hex**: `Salvar seleção/intervalo…`.
- Em `Ferramentas > Salvar intervalo de bytes…`: informe o offset e o tamanho.

A cópia é crua, sem interpretação. O nome sugerido traz o offset e o tamanho.

## Recuperar quadros não referenciados

Em MP4/MOV, o índice (`moov`) diz quais trechos do `mdat` são quadros. Quando um programa corta o vídeo reescrevendo só o índice, os quadros antigos podem continuar no `mdat`, sem que o índice os cite. `Ferramentas > Recuperar quadros não referenciados…` procura, nesses trechos, unidades NAL coerentes com a trilha de vídeo e as grava como **fluxo H.264/H.265 bruto (Annex B)**, precedidas dos parâmetros (SPS e PPS) da trilha. O relatório da extração mostra, por trecho, quantas unidades foram aproveitadas e se havia quadro-chave.

- A opção só fica disponível quando há trechos não referenciados. Se o índice cobre todo o `mdat` (ou o arquivo não é MP4/MOV), nada há a recuperar.
- Para ver o resultado, abra o arquivo `.h264` ou `.h265` em um reprodutor que leia fluxo bruto (por exemplo, VLC ou ffplay). Também é possível abri-lo no próprio VFSA.
- O fluxo pode **não reproduzir** se faltar um quadro-chave no trecho: sem ele, os quadros P e B não têm base para a decodificação.

> Recuperar zero unidades não prova que não há conteúdo residual. O trecho pode ter outro formato, estar fragmentado ou ter sido sobrescrito. E o que foi recuperado é um indício a examinar: nada diz quando ou por quem foi gravado.

## Exportar a trilha de vídeo

`Ferramentas > Exportar trilha de vídeo (Annex B)…` grava uma trilha H.264/H.265 do MP4/MOV como fluxo bruto, com os parâmetros no início. Informe o número da trilha (`track_ID`); em branco vale a primeira. Serve para conferir o vídeo em outro programa sem o contêiner. Se o detalhamento das amostras foi limitado (veja *Limites e cuidados*), só as amostras detalhadas são exportadas, e o resumo avisa.

# Relatório

`Caso > Gerar relatório…` produz um relatório em **HTML**, pronto para impressão em A4, e opcionalmente em **PDF** e em **DOCX** (Word).

## Conteúdo

- Identificação do caso e do perito.
- Versões do programa, dos perfis e do MediaInfo.
- Para cada arquivo: hashes, metadados e o resultado de cada regra, com os valores encontrados e os offsets.
- Anotações do perito, com o trecho hexadecimal se você pedir.
- Figuras escolhidas na aba Gráficos.
- Registro de auditoria.

## Escolher os itens

Em `Itens do relatório`, escolha entre todos os itens do caso, só os visíveis pelo filtro atual da tabela, ou itens marcados um a um. Quando o relatório não inclui todos os itens, a janela mostra **Relatório parcial: N de M itens**. O relatório traz o aviso de que é parcial, e a auditoria registra os SHA-256 dos itens incluídos. Deixe isso claro no laudo.

## Opções

- `Somente achados` omite as regras sem achado, para um relatório mais curto.
- `Incluir trecho hexadecimal das anotações` acrescenta, para cada anotação com intervalo de bytes, até 256 bytes (hex e ASCII) lidos do arquivo original na hora de gerar o relatório.
- `Gerar também PDF` usa o Microsoft Edge, sem abrir janela, e leva alguns segundos.
- `Gerar também DOCX` produz o mesmo conteúdo em Word. As figuras entram no DOCX como imagem, seguidas da tabela-resumo.

## Figuras

Na aba **Gráficos**, monte o gráfico e use `Adicionar ao relatório…`. A figura fica guardada no caso (a inclusão é registrada na auditoria) e entra no relatório sob o primeiro arquivo incluído de mesmo SHA-256. Figuras de arquivos fora da seleção não entram. Na janela do relatório, `Remover` tira uma figura do caso.

# Linha de comando

O instalador inclui o programa `vfsa`, para uso em scripts e em lotes grandes.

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

- `dump` mostra a estrutura lida.
- `verificar` aplica os perfis e mostra o resultado de cada regra.
- `lote` analisa arquivos e pastas e grava em um caso, que pode depois ser aberto na interface.
- `relatorio` gera o relatório do caso. `--docx` e `--pdf` gravam também o Word e o PDF; `--trechos-hex` inclui o trecho hexadecimal das anotações; `--itens` (prefixos de SHA-256, com ao menos 4 caracteres) e `--filtro` (texto no caminho) escolhem os itens. Um relatório com seleção é indicado como parcial.
- `regressao` confere uma pasta de amostras com um instantâneo gravado antes (formato, SHA-256, resumo da estrutura, diagnósticos e resultado das regras). Serve para verificar se uma versão nova do programa muda resultados sobre um acervo de amostras. `--gravar` cria ou refaz o instantâneo, e o código de saída é 1 se houver diferenças.
- `extrair` grava bytes de um intervalo, os quadros não referenciados ou uma trilha de vídeo, como na interface, e mostra o SHA-256 da saída. A saída não pode ficar na pasta do arquivo analisado nem em subpasta dela, e um arquivo existente nunca é substituído.
- `quadros` mostra a sequência de quadros e os GOPs fora do padrão; `--csv` grava a sequência completa.
- `caso reconferir` recalcula os hashes dos itens do caso. O código de saída é 1 se algum item não estiver íntegro.
- `caso duplicados` lista itens de conteúdo idêntico, e `caso datas` mostra a linha do tempo do caso.
- `datas` mostra as datas declaradas em arquivos avulsos, com a referência de fuso e as incoerências.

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
- Em H.265, o tipo de fatia (I, P ou B) depende de o SPS e o PPS correspondentes terem sido vistos no fluxo ou na configuração do arquivo. Sem eles, o tipo não é informado.
- Quadro com fatias de tipos diferentes: um quadro com fatia IDR conta como I; nos demais, vale o tipo da primeira fatia identificada.
- Em MPEG-PS não são lidas datas internas (salvo o bloco MDPM do vídeo H.264).
- A validação C2PA não usa lista de confiança e cobre só o manifesto ativo.

## Boas práticas

- Trabalhe sobre **cópia** da evidência, com o hash conferido.
- Guarde o caso e as anotações em pasta de trabalho, **fora** da mídia examinada.
- Registre no laudo a **versão** do programa e dos perfis, que constam do relatório.
- Ao fim do exame, use `Caso > Reconferir hashes…` e guarde o resultado: ele demonstra que os itens não mudaram durante o trabalho.
- Confirme os achados relevantes por outro meio. O offset informado permite a conferência em qualquer editor hexadecimal.

# Sobre o VFSA

O VFSA é um programa livre, distribuído sob a licença MIT. O código-fonte e as novas versões estão em `https://github.com/demusis/vfsa`.

A ideia de verificar arquivos por políticas vem do MediaConch, e a disposição em painéis sincronizados é inspirada no Elecard Stream Analyzer.

## Componentes de terceiros

- **MediaInfoLib**, de MediaArea.net SARL, licença BSD-2-Clause, distribuída sem modificação.
- **MediaConch**, de MediaArea.net SARL, licença BSD-2-Clause: o esquema Matroska e o formato das políticas que o VFSA importa.
- Bibliotecas Rust, entre elas egui, rusqlite e minijinja.

A lista completa, com as licenças, está no arquivo `THIRD_PARTY.md`, instalado junto com o programa.
