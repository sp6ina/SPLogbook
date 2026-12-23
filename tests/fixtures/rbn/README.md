# RBN / skimmer spot fixtures

**All files in this directory are synthetic.** They were written by hand from the public
descriptions of the line formats; no line was recorded from a DX Cluster node or from the
Reverse Beacon Network. The calls are examples (`…TST`), not real stations.

| File | Content |
| --- | --- |
| `cc_cluster.txt` | CC Cluster: the skimmer line as sent by the RBN (mode, SNR, speed, type) |
| `ar_cluster.txt` | AR Cluster 6: the same fields with wider columns |
| `dx_spider.txt` | DX Spider: mode, SNR without a space, `Q:` and `Z:` tags; no speed or type |
| `damaged.txt` | cut and damaged lines |
| `banner_*.txt` | text sent by a node after the connection |

Format: lines starting with `# ` are comments, `<ESC>` stands for the byte `0x1B`.
