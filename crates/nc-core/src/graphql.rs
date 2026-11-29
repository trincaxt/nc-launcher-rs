//! Cliente GraphQL do nó — o launcher conversa com o headless do usuário
//! (`useTip`, `useBalance`, `useTx` do TS). Timeout/retry equivalentes.

use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use std::time::Duration;

const HTTP_TIMEOUT: Duration = Duration::from_secs(30);
const MAX_RETRIES: u32 = 3;

pub struct GraphQLClient {
    http: reqwest::Client,
    endpoint: String,
}

impl GraphQLClient {
    pub fn new(endpoint: &str) -> Result<Self> {
        let http = reqwest::Client::builder()
            .timeout(HTTP_TIMEOUT)
            .build()
            .context("cliente HTTP")?;
        Ok(Self { http, endpoint: endpoint.to_string() })
    }

    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    pub async fn query(&self, query: &str, variables: Value) -> Result<Value> {
        let body = json!({ "query": query, "variables": variables });
        let mut last_err: Option<anyhow::Error> = None;
        for attempt in 0..MAX_RETRIES {
            match self.http.post(&self.endpoint).json(&body).send().await {
                Ok(resp) => {
                    let status = resp.status();
                    let text = resp.text().await.context("resposta sem corpo")?;
                    if !status.is_success() {
                        last_err = Some(anyhow!("HTTP {status}: {}", &text[..text.len().min(120)]));
                        continue;
                    }
                    let root: Value = serde_json::from_str(&text).context("resposta não é JSON")?;
                    if let Some(errors) = root.get("errors").and_then(|e| e.as_array()) {
                        if !errors.is_empty() {
                            anyhow::bail!("GraphQL errors: {errors:?}");
                        }
                    }
                    return root
                        .get("data")
                        .cloned()
                        .ok_or_else(|| anyhow!("resposta sem 'data'"));
                }
                Err(e) => {
                    last_err = Some(anyhow!("POST falhou (tentativa {attempt}): {e}"));
                }
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow!("POST falhou")))
    }

    /// `useTip`: bloco atual.
    pub async fn get_tip(&self) -> Result<i64> {
        let data = self.query("{ nodeStatus { tip { index } } }", Value::Null).await?;
        Ok(data
            .pointer("/nodeStatus/tip/index")
            .and_then(|v| v.as_i64())
            .unwrap_or(0))
    }

    /// `GetNCGBalance` de transfer.ts: `goldBalance` do agente (decimal em string).
    pub async fn get_gold_balance(&self, address: &str) -> Result<String> {
        let data = self
            .query(
                "query($address: Address!) { goldBalance(address: $address) }",
                json!({ "address": address }),
            )
            .await?;
        Ok(data
            .get("goldBalance")
            .and_then(|v| v.as_str())
            .unwrap_or("0")
            .to_string())
    }

    /// `transferAsset` de transfer.ts: `actionTxQuery.transferAsset`.
    /// Divergências de schema vs o SDK gerado do TS (introspecção do nó v200510):
    /// - `publicKey` migrou para o `actionTxQuery` pai;
    /// - `currency` virou obrigatório (NCG).
    pub async fn action_tx_transfer_asset(
        &self,
        public_key_uncompressed_hex: &str,
        sender_no_0x: &str,
        recipient_no_0x: &str,
        amount: &str,
        memo: Option<&str>,
    ) -> Result<String> {
        let (query, mut vars) = match memo {
            Some(_) => (
                "query($publicKey: String!, $sender: Address!, $recipient: Address!, $amount: String!, $memo: String) {\n  actionTxQuery(publicKey: $publicKey) {\n    transferAsset(sender: $sender, recipient: $recipient, amount: $amount, currency: NCG, memo: $memo)\n  }\n}",
                json!({
                    "publicKey": public_key_uncompressed_hex,
                    "sender": sender_no_0x,
                    "recipient": recipient_no_0x,
                    "amount": amount,
                }),
            ),
            None => (
                "query($publicKey: String!, $sender: Address!, $recipient: Address!, $amount: String!) {\n  actionTxQuery(publicKey: $publicKey) {\n    transferAsset(sender: $sender, recipient: $recipient, amount: $amount, currency: NCG)\n  }\n}",
                json!({
                    "publicKey": public_key_uncompressed_hex,
                    "sender": sender_no_0x,
                    "recipient": recipient_no_0x,
                    "amount": amount,
                }),
            ),
        };
        if let Some(m) = memo {
            vars["memo"] = json!(m);
        }
        let data = self.query(query, vars).await?;
        data.pointer("/actionTxQuery/transferAsset")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .ok_or_else(|| anyhow!("actionTxQuery.transferAsset não devolveu string"))
    }

    /// Consulta o status de Mead Pledge do agente (`CheckContracted`).
    pub async fn get_pledge(&self, agent_address: &str) -> Result<(bool, Option<String>)> {
        let data = self
            .query(
                "query($agentAddress: Address!) {\n  stateQuery {\n    pledge(agentAddress: $agentAddress) {\n      approved\n      patronAddress\n    }\n  }\n}",
                json!({ "agentAddress": agent_address }),
            )
            .await?;
        let approved = data
            .pointer("/stateQuery/pledge/approved")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        let patron = data
            .pointer("/stateQuery/pledge/patronAddress")
            .and_then(|v| v.as_str())
            .map(str::to_string);
        Ok((approved, patron))
    }

    /// `approvePledge` de usePledge.ts: `actionTxQuery.approvePledge`.
    pub async fn action_tx_approve_pledge(
        &self,
        public_key_uncompressed_hex: &str,
        patron_address: &str,
    ) -> Result<String> {
        let data = self
            .query(
                "query($publicKey: String!, $patronAddress: Address!) {\n  actionTxQuery(publicKey: $publicKey) {\n    approvePledge(patronAddress: $patronAddress)\n  }\n}",
                json!({
                    "publicKey": public_key_uncompressed_hex,
                    "patronAddress": patron_address,
                }),
            )
            .await?;
        data.pointer("/actionTxQuery/approvePledge")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .ok_or_else(|| anyhow!("actionTxQuery.approvePledge não devolveu string"))
    }

    /// `stageTransaction` (mutation).
    pub async fn stage_transaction(&self, payload_hex: &str) -> Result<String> {
        let data = self
            .query(
                "mutation($payload: String!) { stageTransaction(payload: $payload) }",
                json!({ "payload": payload_hex }),
            )
            .await?;
        data.get("stageTransaction")
            .and_then(|v| v.as_str())
            .map(str::to_string)
            .ok_or_else(|| anyhow!("stageTransaction vazio"))
    }

    /// `TransactionResult` de transfer.ts — txStatus/blockIndex/blockHash.
    pub async fn get_transaction_result(&self, tx_id: &str) -> Result<Value> {
        let data = self
            .query(
                r#"query($txId: TxId!) {
  transaction {
    transactionResult(txId: $txId) {
      txStatus
      blockIndex
      blockHash
      exceptionNames
    }
  }
}"#,
                json!({ "txId": tx_id }),
            )
            .await?;
        data.pointer("/transaction/transactionResult")
            .cloned()
            .ok_or_else(|| anyhow!("transactionResult ausente"))
    }

    /// `nextTxNonce` (para exibir no wallet).
    pub async fn get_next_nonce(&self, address: &str) -> Result<i64> {
        let data = self
            .query(
                "query($addr: Address!) { transaction { nextTxNonce(address: $addr) } }",
                json!({ "addr": address }),
            )
            .await?;
        Ok(data
            .pointer("/transaction/nextTxNonce")
            .and_then(|v| v.as_i64())
            .unwrap_or(0))
    }
}
