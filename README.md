# Claude Island

Uma "ilha" flutuante no estilo Dynamic Island para **Windows** e **macOS** que
mostra quanto você já usou do Claude Code: a janela de **5 horas** e o limite
**semanal**.

- **Compacta:** pílula com dois anéis (5h e 7d) e a porcentagem de cada um.
  Um ponto verde pulsa quando o Claude Code está em uso.
- **Expandida** (passe o mouse): barras de progresso, quando cada limite reinicia
  (com contagem regressiva em segundos na reta final), mini-gráfico do histórico,
  **projeção** ("no ritmo atual, esgota 15:20") e, se o seu plano tiver, o
  semanal por modelo (Opus/Sonnet). Também lista a **janela de contexto** de cada
  sessão aberta do Claude Code (até 4): projeto, % usada e tokens.
- **Alertas:** ao cruzar **80%** e **95%** chega uma notificação do sistema
  (Windows / macOS); a borda fica âmbar (≥ 80%) e vermelha pulsante (≥ 95%).
- Cores: verde < 50%, âmbar < 80%, vermelho ≥ 80%.

## Como usar

| Ação | Efeito |
|---|---|
| Passar o mouse | Expande |
| Clique esquerdo | Fixa/solta aberta |
| **Ctrl+Alt+I** / **Control+Option+I** (global) | Expande/recolhe de qualquer lugar |
| Arrastar | Move a ilha; perto de um canto/centro/lateral ela encaixa, senão fica onde soltou |
| Clique direito | Fecha o app |
| Ícones de posição (rodapé) | Topo (esquerda/centro/direita) ou lateral (esquerda/direita, em pé) |
| "atualizar" / "sair" | Botões no rodapé da versão expandida |

### Ícone na bandeja / barra de menus

Clique esquerdo expande/recolhe; clique direito abre o menu: ocultar a ilha,
atualizar, **posição**, **monitor**, **tema** (Escuro, Claro, Meia-noite, Dracula, Nord, Solarized e Natal 🎄), **cor de destaque**,
**ocultar quando ocioso** (vira uma faixa fina que expande ao passar o mouse),
notificações, **iniciar com o sistema** (Windows/macOS) e sair.

## Compilar

### Windows

1. Instale o Rust: https://rustup.rs (aceite o toolchain MSVC e o Visual Studio Build Tools que ele sugerir).
2. Na pasta do projeto:

```powershell
cargo build --release
.\target\release\claude-island.exe
```

O `.exe` é independente; você pode copiá-lo para qualquer lugar. Para abrir junto
com o Windows, use "Iniciar com o Windows" no menu da bandeja.

### macOS

1. Instale o Xcode Command Line Tools (`xcode-select --install`) e o Rust (`https://rustup.rs`).
2. Na pasta do projeto:

```bash
cargo build --release
./target/release/claude-island
```

- A ilha roda como app auxiliar (sem ícone no Dock) e permanece visível em todos
  os Spaces e sobre apps em tela cheia.
- Para abrir junto com o macOS, use "Iniciar com o macOS" no menu da barra de
  menus (cria um LaunchAgent em `~/Library/LaunchAgents/com.claude-island.app.plist`).

### Releases automáticas

Ao enviar uma tag `v*` para o GitHub, a Action em `.github/workflows/release.yml`
compila e anexa à release:
- Windows x64: `claude-island.exe` e `claude-island-windows-x64.zip`
- macOS Universal (Apple Silicon + Intel): `claude-island-macos-universal.zip` (`Claude Island.app`)

## De onde vêm os dados

O app usa o mesmo endpoint que o comando `/usage` do Claude Code
(`https://api.anthropic.com/api/oauth/usage`), autenticado com o login que o
Claude Code já salvou:

- **Windows:** `%USERPROFILE%\.claude\.credentials.json`
- **macOS:** macOS Keychain (`Claude Code-credentials`, com suporte a `CLAUDE_CONFIG_DIR`)
  ou `~/.claude/.credentials.json` como fallback.

Notas:
- Você precisa ter feito login no Claude Code com uma assinatura Pro/Max (`claude` → `/login`).
- No macOS, o sistema pode pedir permissão de acesso ao Keychain na primeira consulta
  (escolha "Sempre Permitir" para não perguntar novamente).
- Quando o token expira ou é recusado, o app relê as credenciais automaticamente.
  Se aparecer "Token expirou", basta abrir o Claude Code uma vez.
- O token só é usado na requisição; nada é gravado em disco.
- Se o servidor limitar as consultas (HTTP 429), o app espera mais (respeita o
  `Retry-After` e dobra o intervalo, até 15 min) e mostra a última leitura salva.
- "Em uso" vem de olhar se alguma conversa em `~/.claude/projects` foi escrita no último minuto.
- **Contexto por sessão:** lido do `usage` da última resposta de cada conversa
  (input + cache lido + cache criado). "Aberta" = arquivo escrito nos últimos 30 min.
  O limite é 200k tokens, ou 1M se o modelo for `[1m]` ou o uso já passou de 200k.

> Esse endpoint não é documentado oficialmente e pode mudar. Se mudar, o app
> mostra "Formato de resposta mudou" em vez de quebrar.

## Configuração

Os arquivos ficam em:
- **Windows:** `%APPDATA%\claude-island\`
- **macOS:** `~/Library/Application Support/claude-island/`

O `config.toml` é criado ao mudar algo pelo menu ou arrastando a ilha. Exemplo com os padrões:

```toml
position = "top-center"   # top-left | top-center | top-right | side-left | side-right | free
monitor = 0               # 0 = principal
theme = "dark"            # dark | light | midnight | dracula | nord | solarized | natal
accent = "claude"         # claude | blue | green | purple | pink
interval = 60             # segundos entre consultas (mínimo 30)
notifications = true
warn_at = 80.0
critical_at = 95.0
hotkey = "ctrl+alt+i"
auto_hide = false
```

Variáveis de ambiente (têm prioridade sobre o arquivo):

| Variável | Para quê |
|---|---|
| `CLAUDE_ISLAND_INTERVAL` | Segundos entre consultas (mínimo 30) |
| `CLAUDE_ISLAND_POSITION` | Força a posição (`top-left`, `top-center`, ...) |
| `CLAUDE_CONFIG_DIR` | Se você usa uma pasta de config diferente no Claude Code |
| `CLAUDE_CODE_OAUTH_TOKEN` | Usa este token em vez do arquivo/Keychain (ex.: gerado com `claude setup-token`) |

Na mesma pasta também ficam `history.csv` (7 dias de leituras, usado no gráfico
e na projeção) e `usage-cache.json` (última resposta boa).

## Estrutura

- `src/main.rs` — janela sem bordas, transparente e sempre no topo (eframe/egui),
  animações, desenho, arrastar/encaixar, alertas e a consulta em segundo plano.
- `src/usage.rs` — lê as credenciais (arquivo ou macOS Keychain) e consulta o uso (com cache e tratamento de 429).
- `src/config.rs` — `config.toml` (caminhos nativos de Windows e macOS).
- `src/tray.rs` — ícone e menu da bandeja / barra de menus.
- `src/history.rs` — histórico em disco, gráfico e projeção de consumo.
- `src/sessions.rs` — janela de contexto das sessões abertas.
- `src/activity.rs` — detecta se o Claude Code está em uso.
- `src/sys.rs` — integrações nativas de Windows (DWM, Win32, toast, Registro) e macOS (AppKit, Notification Center, LaunchAgent).
