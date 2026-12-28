"""Writes a tiny llama-architecture GGUF with random weights, for testing the notes runner
without a real model: the grammar still forces valid JSON, so the whole path (chat markers,
prompt decoding, grammar sampling, detokenizing) can run in a second.

    python3 tiny_gguf.py OUT_DIR

Needs numpy and the `gguf` Python package (from llama.cpp's gguf-py).
"""
import os
import sys

import numpy as np
import gguf

out_dir = sys.argv[1]
os.makedirs(out_dir, exist_ok=True)
w = gguf.GGUFWriter(os.path.join(out_dir, "tiny.gguf"), "llama")

n_embd, n_layer, n_head, n_ff, n_ctx = 64, 2, 4, 128, 4096
w.add_name("cloche-tiny-test")
w.add_context_length(n_ctx)
w.add_embedding_length(n_embd)
w.add_block_count(n_layer)
w.add_feed_forward_length(n_ff)
w.add_head_count(n_head)
w.add_head_count_kv(n_head)
w.add_rope_dimension_count(n_embd // n_head)
w.add_layer_norm_rms_eps(1e-5)

# A SentencePiece vocabulary: unknown, the chat markers as control tokens, every byte, and a
# few word pieces.
tokens, scores, types = [], [], []
def tok(t, score, kind):
    tokens.append(t.encode("utf-8"))
    scores.append(score)
    types.append(kind)
tok("<unk>", 0.0, gguf.TokenType.UNKNOWN)
tok("<s>", 0.0, gguf.TokenType.CONTROL)
tok("</s>", 0.0, gguf.TokenType.CONTROL)
for t in ["<|im_start|>", "<|im_end|>", "<think>", "</think>"]:
    tok(t, 0.0, gguf.TokenType.CONTROL)
for b in range(256):
    tok("<0x%02X>" % b, 0.0, gguf.TokenType.BYTE)
for i, t in enumerate(["▁the", "▁a", "▁and", "▁to", "▁I", "'ll", "▁plan", "▁call", "▁notes"]):
    tok(t, -float(i), gguf.TokenType.NORMAL)
w.add_tokenizer_model("llama")
w.add_token_list(tokens)
w.add_token_scores(scores)
w.add_token_types(types)
w.add_bos_token_id(1)
w.add_eos_token_id(4)  # <|im_end|>
w.add_add_bos_token(False)

rng = np.random.default_rng(7)
def t(name, *shape):
    w.add_tensor(name, (rng.standard_normal(shape) * 0.05).astype(np.float32))
n_vocab = len(tokens)
t("token_embd.weight", n_vocab, n_embd)
w.add_tensor("output_norm.weight", np.ones(n_embd, dtype=np.float32))
t("output.weight", n_vocab, n_embd)
for i in range(n_layer):
    w.add_tensor(f"blk.{i}.attn_norm.weight", np.ones(n_embd, dtype=np.float32))
    for p in ["attn_q", "attn_k", "attn_v", "attn_output"]:
        t(f"blk.{i}.{p}.weight", n_embd, n_embd)
    w.add_tensor(f"blk.{i}.ffn_norm.weight", np.ones(n_embd, dtype=np.float32))
    t(f"blk.{i}.ffn_gate.weight", n_ff, n_embd)
    t(f"blk.{i}.ffn_up.weight", n_ff, n_embd)
    t(f"blk.{i}.ffn_down.weight", n_embd, n_ff)

w.write_header_to_file()
w.write_kv_data_to_file()
w.write_tensors_to_file()
w.close()
