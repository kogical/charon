# Download the web client build into .cache/webclient/<version> (default: current prod)
[group('webclient')]
webclient-fetch version='':
    bun scripts/ts/src/webclient/fetch.ts {{version}}

# Print imports/exports of a downloaded WebClient.wasm
[group('webclient')]
wasm-info path:
    bun scripts/ts/src/webclient/wasm-info.ts '{{path}}'


# Compare a build's ABI with compat/baseline.json (default: current prod); writes a Markdown report
[group('webclient')]
abi-check version='':
    bun scripts/ts/src/webclient/abi.ts check {{version}}

# Make a build the verified ABI baseline, after joining a game on it (updates compat/)
[group('webclient')]
abi-baseline version='':
    bun scripts/ts/src/webclient/abi.ts baseline {{version}}
