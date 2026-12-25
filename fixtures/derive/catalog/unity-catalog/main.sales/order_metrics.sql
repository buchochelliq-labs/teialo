-- main.sales.order_metrics (METRIC_VIEW)
-- Comment: Agreed order metrics for dashboards.
version: 1.1
source: main.sales.fct_orders
filter: status IN ('paid', 'shipped')
dimensions:
  - name: order_month
    expr: date_trunc('MONTH', ordered_at)
measures:
  - name: average_order_value
    expr: SUM(net_revenue) / COUNT(DISTINCT order_id)
  - name: buyers
    expr: COUNT(DISTINCT customer_id)
