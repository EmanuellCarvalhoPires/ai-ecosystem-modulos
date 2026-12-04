# Módulos opcionais do AI Ecosystem

Repositório dos módulos opcionais do [AI Ecosystem](https://github.com/EmanuellCarvalhoPires/ai-ecosystem-app), um app desktop para Windows em que a IA trabalha junto com você nas suas notas. Cada módulo é um processo separado que fala JSON-RPC com o Core do app e é instalado pelo próprio app, em Configurações → Catálogo de módulos.

| Pasta | Processo | Origem |
| --- | --- | --- |
| `moldes/` | `modulo-moldes.exe` | antigo `crates/templates` |
| `sticky-foco-ditado/` | `modulo-sticky.exe` | antigo `crates/sticky` |
| `grafo-codigo/` | `modulo-grafo.exe` | antigo `crates/codigo` |
| `busca-ia-local/` | `modulo-busca.exe` | antigo `crates/busca` |

O app continua usando essas bibliotecas por caminho, porque o Git nativo grava changelog com os moldes e as telas ainda estão na casca. Cada pasta tem `modulo.json`, a skill de entrevista (quando o módulo tem tools de IA) e um executável que fala JSON-RPC com o Core.

## Download

Os pacotes `.zip` de cada módulo ficam na aba **Releases** deste repositório; o `catalogo.json` da raiz lista as versões e o SHA-256 de cada pacote. A instalação é sempre feita por clique no app, com verificação do tamanho e do SHA-256.

## Compilar e empacotar

Pré-requisitos: Rust estável com o alvo MSVC.

```powershell
cargo test --workspace
.\empacotar.ps1
```

Os pacotes saem em `dist/`. No app, em Configurações → Catálogo de módulos, use **Instalar pacote local** para testar um pacote sem publicar.

## Licença

[MIT](LICENSE)
