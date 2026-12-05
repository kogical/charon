# Download the web client build into .cache/webclient/<version> (default: current prod)
[group('webclient')]
webclient-fetch version='':
    scripts/bash/fetch-webclient.sh {{version}}

# Print imports/exports of a downloaded WebClient.wasm
[group('webclient')]
wasm-info path:
    node scripts/js/wasm-info.mjs '{{path}}'


# Compare a build's ABI with compat/baseline.json (default: current prod); writes a Markdown report
[group('webclient')]
abi-check version='':
    scripts/bash/abi.sh check {{version}}

# Make a build the verified ABI baseline, after joining a game on it (updates compat/)
[group('webclient')]
abi-baseline version='':
    scripts/bash/abi.sh baseline {{version}}
