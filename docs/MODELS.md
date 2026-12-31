# Models

Kept uses one search model,
[kept-embedding-v1](https://huggingface.co/codexofc/kept-embedding-v1). I trained it for short
technical notes in English and French, and its page says how. It is downloaded once by `kept
init` and checked against a fixed hash.

I strongly recommend keeping it: the search is built around what it produces. You can still use
another one:

```sh
kept models                          # the list, and the one in use
kept models use granite-multilingual
```

The others only compare meanings. They do not produce the list of terms that Kept also searches
with, so expect them to miss more.

After a change of model your notes are read again in the background. The previous model answers
until the new one is ready.
