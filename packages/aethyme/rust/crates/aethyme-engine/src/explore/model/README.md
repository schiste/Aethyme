# Embedding model

`vectors.bin` and `vocabulary.txt` are derived from
[`minishlab/blink-code-16M-int8`](https://huggingface.co/minishlab/blink-code-16M-int8),
revision `fab6ed20c9564d7c2b285cabcb977b21544bcd2c`, published under the MIT
license by Minish Lab.

- `vocabulary.txt`: the 62,500 WordPiece tokens, one per line. The line number
  is the token's row in `vectors.bin`. Line 61,610, forty counting digits, is
  replaced by `##[removed]` because secret scanners take it for an access token.
- `vectors.bin`: the first 128 of 256 dimensions, each value divided by 0.75
  times the root mean square of all values, rounded, clipped to -2..2, stored
  plus 8 in 4 bits. Two values per byte, the first in the low half. Five levels
  instead of fifteen compress to 2.4 MB instead of 3.7 MB, and each archive
  holds two programs with a copy.

Right file in the first two, 121 questions in 14 repositories, without and with
guessed names: fifteen levels 58% and 86%, five levels 57% and 86%, three levels
55% and 82%, fifteen levels in 64 dimensions 54% and 83%.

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
