---
title: Home
description: aioasr writes down speech in async Python. It runs on your own machine, on Linux, macOS and Windows, without a GPU or an API key.
template: home.html
---

<section class="hero" markdown="0">
<div class="hero-text">
<h1>Speech to text, in async Python.</h1>
<p>It runs on your own machine, without a GPU or an API key. One CPU core writes down a minute of speech in {{ minute }} seconds.</p>
<!-- home:install -->
<p class="actions"><a class="button" href="getting-started/quickstart/">Quickstart</a><a class="button quiet" href="guides/">Guides</a></p>
</div>
<!-- home:mark -->
</section>

<!-- home:stage -->

<section class="band" markdown="0">
<div class="words">
<h2>An hour of talk, before your coffee is ready.</h2>
<p>The engine has its own code for each kind of processor, from a laptop with AVX2 to a cheap server that has none, and for ARM. It picks the best one when it loads.</p>
<p>The model takes about {{ memory }} MB of memory and loads in {{ load }} ms. Your event loop stays free while it works.</p>
<p><a class="button small" href="guides/performance/">Performance</a></p>
</div>
<!-- home:race -->
</section>

<section class="band turned" markdown="0">
<!-- home:languages -->
<div class="words">
<h2>{{ languages }} languages, one argument.</h2>
<p>Name the language, and its model is downloaded from Hugging Face once, between 30 and 40 MB. It stays <a href="guides/models/">in your cache folder</a>, so the next run needs no network.</p>
<p>If you do not know the language, aioasr can <a href="guides/languages/#detect-the-language">listen for it first</a>.</p>
<p><a class="button small" href="guides/languages/">All languages</a></p>
</div>
</section>

<section class="board" markdown="0">
<!-- home:board -->
</section>
