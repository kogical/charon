# Where the .ROBLOSECURITY cookie lives (gitignored, mode 0600). Code reads it from here.
roblosecurity := justfile_directory() / ".secrets/roblosecurity"

# Copy .ROBLOSECURITY from the logged-in debug Chrome (run `just chrome` first)
[group('secrets')]
secret-from-chrome:
    node scripts/js/cookie-from-chrome.mjs '{{roblosecurity}}'

# Paste .ROBLOSECURITY by hand (hidden input)
[group('secrets')]
secret-set:
    scripts/bash/secret-set.sh '{{roblosecurity}}'

# Check the stored cookie is valid (prints username only)
[group('secrets')]
secret-check:
    scripts/bash/secret-check.sh '{{roblosecurity}}'
