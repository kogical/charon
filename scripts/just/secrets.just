# Where the .ROBLOSECURITY cookie lives (gitignored, mode 0600). Code reads it from here.
roblosecurity := justfile_directory() / ".secrets/roblosecurity"

# Copy .ROBLOSECURITY from the logged-in debug Chrome (run `just chrome` first)
[group('secrets')]
secret-from-chrome:
    bun scripts/ts/src/secrets/secret.ts from-chrome '{{roblosecurity}}'

# Paste .ROBLOSECURITY by hand (hidden input)
[group('secrets')]
secret-set:
    bun scripts/ts/src/secrets/secret.ts set '{{roblosecurity}}'

# Check the stored cookie is valid (prints username only)
[group('secrets')]
secret-check:
    bun scripts/ts/src/secrets/secret.ts check '{{roblosecurity}}'
