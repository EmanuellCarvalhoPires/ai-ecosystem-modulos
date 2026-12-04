//! Laço JSON-RPC em linhas, o mesmo protocolo do Core (ADR 0028).

use std::io::{BufRead, BufReader, Write};

use serde_json::{json, Value};

/// Lê stdin e responde no stdout até `modulo/encerrar` ou o fim da entrada.
pub fn servir(atender: &mut impl FnMut(&str, Value) -> Result<Value, String>) {
    let stdin = std::io::stdin();
    let mut linhas = BufReader::new(stdin.lock()).lines();
    let mut saida = std::io::stdout().lock();
    while let Some(Ok(linha)) = linhas.next() {
        if linha.trim().is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<Value>(&linha) else {
            continue;
        };
        let Some(metodo) = msg.get("method").and_then(Value::as_str) else {
            continue;
        };
        let id = msg.get("id").cloned().unwrap_or(Value::Null);
        let params = msg.get("params").cloned().unwrap_or_else(|| json!({}));
        if metodo == "modulo/encerrar" {
            responder(&mut saida, &id, &json!({ "ok": true }));
            break;
        }
        match atender(metodo, params) {
            Ok(resultado) => responder(&mut saida, &id, &resultado),
            Err(mensagem) => responder_erro(&mut saida, &id, &mensagem),
        }
    }
}

fn responder(saida: &mut impl Write, id: &Value, resultado: &Value) {
    let _ = writeln!(
        saida,
        "{}",
        json!({ "jsonrpc": "2.0", "id": id, "result": resultado })
    );
    let _ = saida.flush();
}

fn responder_erro(saida: &mut impl Write, id: &Value, mensagem: &str) {
    let _ = writeln!(
        saida,
        "{}",
        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": -32000, "message": mensagem } })
    );
    let _ = saida.flush();
}
