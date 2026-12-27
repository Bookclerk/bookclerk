# Reader test (measurement only)

Do books that the same readers like sit close together in the model's space?
`fetch.py` and `embed.py` build the inputs and `head.py` prints the scores
(popularity, mean of liked, five nearest liked; top 20).

Data: goodbooks-10k (CC BY-SA 4.0). Use it only for measuring. It never
enters a training set, a teacher cache, the corpus snapshot or the training
bucket. `books.csv` and the ratings saved as `r.npy` (user id, book id,
rating) go in `../data/`.

`embed_pt.py <stock or weights.pt> <out.npz>` embeds the same texts with our own
weights on a GPU, and `head3.py <seed> <npz>` is `head.py` for a named file, stopped
after the first three lines.
