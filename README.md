# charon

> [!CAUTION]
> ## ⚠️ Not affiliated with Roblox ⚠️
>
> **charon is an independent, unofficial project. Roblox Corporation did not make it, is not involved with it, does not support it and has not approved it in any way.**
>
> - We are **not** connected to Roblox Corporation: not partners, not employees, not sponsored.
> - charon **does not contain or share** any Roblox code, files or assets. When you run it, it downloads the engine straight from Roblox's own servers, just like your web browser does.
> - "Roblox" is a trademark of Roblox Corporation. We only use the name to describe what charon works with.
> - **Please don't contact Roblox for help with charon.** Report problems here instead.
> - Using charon is up to you. You are responsible for following [Roblox's Terms of Use](https://www.roblox.com/info/terms).

Run Roblox's official web client natively, without a browser.

Roblox now ships its engine as WebAssembly for in-browser play. charon is a Rust host that loads that same engine from Roblox's CDN and runs it with native graphics (wgpu), windowing, audio and networking, replacing the JavaScript glue the browser would normally provide.

> **Status:** early research and scaffolding. Nothing playable yet.

## Docs

See [`docs/`](docs/README.md): how the web client boots, what it downloads, what the wasm module needs from its host, and the native architecture.

## Development

```sh
just          # list recipes
just ci       # lint + test
```

Details in [docs/development.md](docs/development.md).

## License

[Apache-2.0](LICENSE)
