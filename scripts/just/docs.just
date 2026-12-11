# Check docs/ against docs/WRITING.md (size limits, metadata, links, index; warns on stale docs)
[group('docs')]
docs-check:
    node scripts/js/docs-check.mjs
