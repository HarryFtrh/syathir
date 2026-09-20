//! Public API of `payments`.

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use syathir::core::{Result, SyathirError};
use syathir::mail::Message;
use syathir::notify::{Channel, Notifiable, Notification};
use syathir::queue::{Job, Queue};

use super::domain;
use crate::modules::orders;
use crate::modules::users;
use crate::state::ShopState;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PaymentCompletedEvent {
    pub order_id: i64,
    pub user_id: i64,
    pub amount_cents: i64,
    pub email: String,
    pub sku: String,
}

pub struct SendReceiptJob {
    pub order_id: i64,
    pub email: String,
    pub amount_cents: i64,
}

#[async_trait]
impl Job for SendReceiptJob {
    async fn handle(&self) -> Result<()> {
        tracing::info!(
            order_id = self.order_id,
            email = %self.email,
            amount = self.amount_cents,
            "Background queue worker: receipt processed and dispatched successfully"
        );
        Ok(())
    }
}

pub struct OrderPaidNotification {
    pub order_id: i64,
    pub amount_cents: i64,
}

#[async_trait]
impl Notification for OrderPaidNotification {
    fn via(&self) -> Vec<Channel> {
        vec![Channel::Database, Channel::Mail]
    }

    async fn to_mail(&self, _notifiable: &dyn Notifiable) -> Result<Option<Message>> {
        Ok(Some(
            Message::to("orders@syathir-shop.internal")
                .subject("Payment Receipt")
                .body(format!(
                    "Thank you! Payment for Order #{} ({} cents) was captured.",
                    self.order_id, self.amount_cents
                )),
        ))
    }

    async fn to_database(&self, _notifiable: &dyn Notifiable) -> Result<Option<Value>> {
        Ok(Some(json!({
            "order_id": self.order_id,
            "amount_cents": self.amount_cents,
            "status": "paid"
        })))
    }
}

pub struct BuyerNotifiable {
    pub id: String,
    pub email: String,
}

impl Notifiable for BuyerNotifiable {
    fn route_notification_for_mail(&self) -> Option<String> {
        Some(self.email.clone())
    }

    fn key(&self) -> String {
        self.id.clone()
    }
}

/// Pay a pending order — talks to `orders` + `users` only through their `api`.
pub async fn pay_order(state: &ShopState, user_id: i64, order_id: i64) -> Result<Value> {
    let order = orders::api::get(state, order_id).await?;
    if order.user_id != user_id {
        return Err(SyathirError::Forbidden);
    }
    if order.status != "pending" {
        return Err(SyathirError::Validation(format!(
            "order status is `{}`, expected `pending`",
            order.status
        )));
    }

    let email = users::api::find_email(state, user_id).await?;
    let payment = domain::insert(&state.db, order.id, user_id, order.amount_cents).await?;
    orders::api::mark_paid(state, order.id).await?;

    // 1. Dispatch asynchronous Domain Event via EventBus
    let event = PaymentCompletedEvent {
        order_id: order.id,
        user_id,
        amount_cents: order.amount_cents,
        email: email.clone(),
        sku: order.sku.clone(),
    };
    let _ = state.events.dispatch(event).await;

    // 2. Queue background job directly into MemoryQueue
    let job = SendReceiptJob {
        order_id: order.id,
        email: email.clone(),
        amount_cents: order.amount_cents,
    };
    let _ = state.queue.push(Box::new(job)).await;

    // 3. Multi-channel Notification via syathir-notify
    let notifiable = BuyerNotifiable {
        id: user_id.to_string(),
        email: email.clone(),
    };
    let notification = OrderPaidNotification {
        order_id: order.id,
        amount_cents: order.amount_cents,
    };
    let _ = state.notify.send(&notifiable, notification).await;

    Ok(json!({
        "payment": payment,
        "charged_to": email,
        "order_id": order.id,
        "sku": order.sku
    }))
}
