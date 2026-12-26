# TODIOX — navegador experimental

Protótipo para Windows 11 em **Rust + WebView2**, com navegação e painel lateral retrátil com animação e WebView2.

## Executar no PowerShell

Requisitos: Rust MSVC, Visual Studio C++ Build Tools e WebView2 Runtime.

```powershell
git clone https://github.com/failfortestes2020/meu_navegador.git
cd meu_navegador
cargo run
```

Para gerar um executável otimizado:

```powershell
cargo build --release
.\target\release\meu-navegador.exe
```

## Estado da versão 0.1

Implementados no código: janela, painel lateral, endereço e pesquisa, botões voltar/avançar/atualizar e atalhos para sites.

**Implementados no código:** múltiplas abas WebView2, atualização de URL após carregamento, favicon básico e leitura de RAM em thread separada.\n\n**Ainda não implementados:** suspensão/descarte seguro de abas inativas, perfis isolados, favoritos persistentes, downloads próprios e personalização avançada.

**Atenção:** alterações recentes ainda precisam de compilação e teste no Windows; podem exigir ajustes de API de Wry/Tao. Não use como navegador principal.
