# Launch Chrome with CDP on :9222 using the project-local profile copy
[group('browser')]
chrome *url='about:blank':
    bun scripts/ts/src/browser/chrome.ts {{url}}

# Re-copy ~/.config/google-chrome into .chrome-debug/ and launch
[group('browser')]
chrome-refresh *url='about:blank':
    bun scripts/ts/src/browser/chrome.ts --refresh {{url}}

# Open a URL in the debug Chrome, wait, dump page state/console/screenshot
[group('browser')]
inspect url='https://play.roblox.com/games/start?placeId=2551991523' wait='20000' out='.cache/shot.png':
    bun scripts/ts/src/browser/inspect.ts '{{url}}' '{{out}}' {{wait}}
