# The TypeScript scripts in scripts/ts/ (see docs/dev/scripts.md).

# Install the scripts' dev dependencies (type definitions) exactly as scripts/ts/bun.lock pins them
[group('scripts')]
scripts-install:
    cd scripts/ts && bun install --frozen-lockfile --silent

# Format the scripts with `bun fmt`
[group('scripts')]
scripts-fmt:
    cd scripts/ts && bun fmt

# Check the scripts' formatting, lint them with oxlint, and type-check them with `bun check`
[group('scripts')]
scripts-lint: scripts-install
    cd scripts/ts && bun fmt --check
    cd scripts/ts && bunx oxlint --deny-warnings
    cd scripts/ts && bun check

# Run the scripts' unit tests with `bun test`
[group('scripts')]
scripts-test:
    cd scripts/ts && bun test
