# Open the manager window (builds `charon` too, so Launch finds it next to the manager)
[group('manager')]
manager:
    cargo build -p charon
    cargo run -p charon-manager
