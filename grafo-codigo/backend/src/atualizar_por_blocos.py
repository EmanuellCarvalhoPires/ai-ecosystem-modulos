"""Atualiza o grafo do Graphify por blocos de arquivos mudados (AIE-211).

Uso: python -I atualizar_por_blocos.py <raiz do repositório> <lista.json>
`lista.json` é uma lista de blocos, cada um uma lista de caminhos relativos à raiz.

Usa a API do próprio Graphify (`graphify.watch._rebuild_code` com `changed_paths`): cada bloco
reextrai só os arquivos dele (os apagados saem do grafo), resolve as chamadas contra os nós já
gravados dos demais arquivos e reagrupa as comunidades reaproveitando as anteriores. Rodar o
repositório inteiro de uma vez trava no resolvedor de chamadas cruzadas.
"""

import json
import os
import sys
import time
from pathlib import Path


def main() -> int:
    raiz = Path(sys.argv[1]).resolve()
    lista = Path(sys.argv[2])
    blocos = json.loads(lista.read_text(encoding="utf-8"))
    try:
        lista.unlink()
    except OSError:
        pass
    os.chdir(raiz)
    from graphify.watch import _rebuild_code

    total = len(blocos)
    inicio_geral = time.time()
    for numero, bloco in enumerate(blocos, start=1):
        inicio = time.time()
        caminhos = [raiz / arquivo for arquivo in bloco]
        print(f"BLOCO {numero}/{total}: {len(bloco)} arquivo(s), a partir de {bloco[0]}", flush=True)
        ok = _rebuild_code(raiz, changed_paths=caminhos, block_on_lock=True)
        if not ok:
            print(f"FALHOU no bloco {numero}/{total}", flush=True)
            return 1
        print(f"BLOCO {numero}/{total} ok em {time.time() - inicio:.0f} s", flush=True)
    print(f"CONCLUIDO: {total} bloco(s) em {time.time() - inicio_geral:.0f} s", flush=True)
    return 0


if __name__ == "__main__":
    sys.exit(main())
