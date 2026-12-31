# Extractor

Java programs that ask Minecraft's own code for what its files don't say. Each is a single source file, run with the game on the class path.

| File | Purpose | When it runs |
|---|---|---|
| `Extract.java` | Block states, models that exist only in code, and entity shapes | During `aibuilder setup` |
| `Support.java` | What each block needs around it to stay in place, saved as `crates/core/data/support.json` | By hand, after a new Minecraft release |
| `GameQuads.java` | Every block model as the game bakes it, for the `matches_game` test | By hand, when checking the model code |
| `WorldCheck.java` | Opens an exported world with the game's code to see if it is valid | By hand, when changing world export |

To run one by hand, use the JDK that the Minecraft version needs, and put the game and its libraries on the class path:

```
java -cp "client.jar;libraries/*" extractor/Support.java OUTPUT_FOLDER
```

`client.jar` is in `%LOCALAPPDATA%\AIBuilder\<version>` after setup. The libraries are listed in Mojang's version file for that release.

Which release added each block is worked out by `python tools/versions.py`.

## Moving to a new Minecraft version

1. Change `DEFAULT_VERSION` in `crates/assets/src/setup.rs`.
2. Run `aibuilder setup`, and fix `Extract.java` where the game's code has changed.
3. Run `Support.java` and `tools/versions.py` to update the files in `crates/core/data`.
4. Run `cargo test --workspace`.
