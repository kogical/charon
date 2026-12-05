# Download the web client build into .cache/webclient/<version> (default: current prod)
[group('webclient')]
webclient-fetch version='':
    scripts/bash/fetch-webclient.sh {{version}}

# Print imports/exports of a downloaded WebClient.wasm
[group('webclient')]
wasm-info path:
    node scripts/js/wasm-info.mjs '{{path}}'

# Check that .secrets/roblosecurity is a valid login cookie (prints the user, never the cookie)
[group('webclient')]
secret-check:
    scripts/bash/secret-check.sh
