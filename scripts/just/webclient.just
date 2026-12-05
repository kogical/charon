# Download the web client build into .cache/webclient/<version> (default: current prod)
[group('webclient')]
webclient-fetch version='':
    scripts/bash/fetch-webclient.sh {{version}}

# Print imports/exports of a downloaded WebClient.wasm
[group('webclient')]
wasm-info path:
    node scripts/js/wasm-info.mjs '{{path}}'

