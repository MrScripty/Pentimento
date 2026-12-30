# Third-party notices

Code in Pentimento that comes from other projects keeps the license of its
authors. Vendored packages are listed in [vendor/README.md](vendor/README.md).

## SculptGL

Parts of the triangle splitting and collapsing in `crates/sculpting/src/tessellation`
and of `crates/painting/src/half_edge` are adapted from
[SculptGL](https://github.com/stephomi/sculptgl).

```text
MIT License

Copyright (c) 2019 Stéphane GINIER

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
```

## Crispen

The linear RGB gamut conversions in `crates/color/src/lib.rs` adapt the
primaries and Bradford chromatic adaptation from
[Crispen's gamut.rs](https://github.com/MrScripty/Crispen/blob/7d8006c1642920f03ce0387cf669a84aecce99d5/crates/crispen-core/src/color/gamut.rs).
Copyright (c) 2026 Puma. See the [MIT license](crates/color/CRISPEN-LICENSE).
