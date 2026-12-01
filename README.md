# Claude Island

Uma "ilha" flutuante no topo da tela, estilo Dynamic Island, que mostra quanto
você já usou do Claude Code: a janela de **5 horas** e o limite **semanal**.

- **Compacta:** pílula preta com dois anéis (5h e 7d) e a porcentagem de cada um.
- **Expandida** (passe o mouse): barras de progresso, quando cada limite reinicia
  e, se o seu plano tiver, o semanal por modelo (Opus/Sonnet).
- Cores: verde < 50%, âmbar < 80%, vermelho ≥ 80%.

## Como usar

| Ação | Efeito |
|---|---|
| Passar o mouse | Expande |
| Clique esquerdo | Fixa/solta aberta |
| Clique direito | Fecha o app |
| Ícones de posição | No rodapé da versão expandida: topo (esquerda/centro/direita) ou lateral (esquerda/direita). A escolha é salva em `%APPDATA%\claude-island\position.txt` |
| "atualizar" / "sair" | Botões no rodapé da versão expandida |

## Compilar no Windows

1. Instale o Rust: https://rustup.rs (aceite o toolchain MSVC e o Visual Studio Build Tools que ele sugerir).
2. Na pasta do projeto:

```powershell
cargo build --release
.\target\release\claude-island.exe
```

O `.exe` é independente; você pode copiá-lo para qualquer lugar.

### Abrir junto com o Windows

`Win + R` → `shell:startup` → crie um atalho para o `claude-island.exe` nessa pasta.

## De onde vêm os dados

O app usa o mesmo endpoint que o comando `/usage` do Claude Code
(`https://api.anthropic.com/api/oauth/usage`), autenticado com o login que o
Claude Code já salvou em `%USERPROFILE%\.claude\.credentials.json`.

- Você precisa ter feito login no Claude Code com uma assinatura Pro/Max (`claude` → `/login`).
- O arquivo é relido a cada consulta, então quando o Claude Code renova o token,
  o app pega o novo sozinho. Se aparecer "Token expirou", basta abrir o Claude Code uma vez.
- O token só é usado na requisição; nada é gravado.

> Esse endpoint não é documentado oficialmente e pode mudar. Se mudar, o app
> mostra "Formato de resposta mudou" em vez de quebrar.

## Configuração (variáveis de ambiente)

| Variável | Padrão | Para quê |
|---|---|---|
| `CLAUDE_ISLAND_INTERVAL` | `60` | Segundos entre consultas (mínimo 30) |
| `CLAUDE_ISLAND_POSITION` | — | Força a posição: `top-left`, `top-center`, `top-right`, `side-left` ou `side-right` |
| `CLAUDE_CONFIG_DIR` | — | Se você usa uma pasta de config diferente no Claude Code |
| `CLAUDE_CODE_OAUTH_TOKEN` | — | Usa este token em vez do arquivo (ex.: gerado com `claude setup-token`) |

## Estrutura

- `src/usage.rs` — lê as credenciais e consulta o uso.
- `src/main.rs` — janela sem bordas, transparente e sempre no topo (eframe/egui),
  animação de expandir e desenho da pílula.
