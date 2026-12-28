"""Direct CLI entry point forwarding to core.cli:main."""
from core.cli import main

if __name__ == "__main__":
    raise SystemExit(main())
