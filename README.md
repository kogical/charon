# charon

Run Roblox's official web client natively, without a browser.

Roblox now ships its engine as WebAssembly for in-browser play. charon is a Rust host that loads that same engine from Roblox's CDN and runs it with native graphics (wgpu), windowing, audio and networking, replacing the JavaScript glue the browser would normally provide.

> **Status:** early research and scaffolding. Nothing playable yet.

charon is an unofficial project and isn't affiliated with or endorsed by Roblox Corporation. It doesn't redistribute any Roblox code or assets; the engine is downloaded from Roblox at runtime, as in a browser.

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
