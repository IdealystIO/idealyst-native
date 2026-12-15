pub async fn load_customers(query: String) -> Result<Vec<String>, String> {
    Ok(["Northwind · Enterprise", "Contoso · Team"]
        .into_iter()
        .filter(|row| row.to_lowercase().contains(&query.to_lowercase()))
        .map(String::from)
        .collect())
}
