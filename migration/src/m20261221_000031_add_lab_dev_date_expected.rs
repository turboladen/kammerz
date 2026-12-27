use sea_orm_migration::prelude::*;

#[derive(DeriveMigrationName)]
pub struct Migration;

#[async_trait::async_trait]
impl MigrationTrait for Migration {
    async fn up(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        // The date the lab says the order will be ready. Nullable, no backfill.
        // The guard keeps a re-run after a partial failure a no-op.
        if manager
            .has_column("development_labs", "date_expected")
            .await?
        {
            return Ok(());
        }
        manager
            .alter_table(
                Table::alter()
                    .table(DevelopmentLabs::Table)
                    .add_column(ColumnDef::new(DevelopmentLabs::DateExpected).text().null())
                    .to_owned(),
            )
            .await
    }

    async fn down(&self, manager: &SchemaManager) -> Result<(), DbErr> {
        manager
            .alter_table(
                Table::alter()
                    .table(DevelopmentLabs::Table)
                    .drop_column(DevelopmentLabs::DateExpected)
                    .to_owned(),
            )
            .await
    }
}

#[derive(Iden)]
enum DevelopmentLabs {
    Table,
    DateExpected,
}
