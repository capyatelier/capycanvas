# Web client

Start with the [Web guide](../../docs/development/web.md).

- The pure `.test.mjs` suites listed in the [Web guide](../../docs/development/web.md#tests)
  run under `node --test`. The other `.test.mjs` files are browser journeys that
  `test.mjs` and `device.test.mjs` import.
- The shared `assets/icons/`, `assets/brush-previews/` and `assets/filter-previews/` are linked here by `build.sh`.
- Tablet Chrome sessions follow the [device rules](../../docs/development/devices.md).
