# Embedding model

`vectors.bin` and `vocabulary.txt` are derived from
[`minishlab/blink-code-16M-int8`](https://huggingface.co/minishlab/blink-code-16M-int8),
revision `fab6ed20c9564d7c2b285cabcb977b21544bcd2c`, published under the MIT
license by Minish Lab.

- `vocabulary.txt`: the 62,500 WordPiece tokens, one per line. The line number
  is the token's row in `vectors.bin`. Line 61,610, forty counting digits, is
  replaced by `##[removed]` because secret scanners take it for an access token.
- `vectors.bin`: the first 128 of 256 dimensions, each value divided by
  `2.5 * std / 7`, rounded, clipped to -7..7, stored plus 8 in 4 bits. Two
  values per byte, the first in the low half.

On 200 questions the reduced vectors order files as well as the full ones
(right file in the first two: 85% and 84% on 14 repositories).

## MIT License

Copyright (c) Minish Lab

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
