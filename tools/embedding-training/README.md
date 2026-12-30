# Embedding model training

The scripts that train Bookclerk's embedding model, score it and pack it.
[Training the embedding model](../../docs/internals/embedding-training.md)
explains the method and how to run each step.

| Path | What it holds |
| --- | --- |
| `recipe.toml` | How `bookclerk-a8m-1` was made: models, goals, settings and the bar |
| `environment.example.toml` | Your paths, graphics card and servers; copy it to `environment.toml` |
| `embedding_training/` | One module a step; `python -m embedding_training --help` lists them |
| `test-sets/` | The test books: ids, titles and labels; `unseen-works.jsonl` holds ids and languages only |
| `requirements.in`, `requirements.txt` | The packages, and the same locked with hashes |

The tests run without the packages:

```bash
python3 scripts/tests/test_embedding_training.py
```
