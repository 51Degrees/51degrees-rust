/* *********************************************************************
 * This Original Work is copyright of 51 Degrees Mobile Experts Limited.
 * Copyright 2026 51 Degrees Mobile Experts Limited, Davidson House,
 * Forbury Square, Reading, Berkshire, United Kingdom RG1 3EU.
 *
 * This Original Work is licensed under the European Union Public Licence
 * (EUPL) v.1.2 and is subject to its terms as set out below.
 *
 * If a copy of the EUPL was not distributed with this file, You can obtain
 * one at https://opensource.org/licenses/EUPL-1.2.
 *
 * The 'Compatible Licences' set out in the Appendix to the EUPL (as may be
 * amended by the European Commission) shall be deemed incompatible for
 * the purposes of the Work and the provisions of the compatibility
 * clause in Article 5 of the EUPL shall not apply.
 *
 * If using the Work as, or as part of, a network application, by
 * including the attribution notice(s) required under Article 5 of the EUPL
 * in the end user terms of the application under an appropriate heading,
 * such notice(s) shall fulfill the requirements of that article.
 * ********************************************************************* */

/*
 * Compiled by build.rs to check the C functions and structures declared by
 * hand in src/lib.rs. Rust cannot see a C header, so a changed parameter list
 * or structure would still build and then pass the wrong arguments or read the
 * wrong memory. Declaring a function again with different parameters is an
 * error in C, and so is an array of negative size, which the macros below
 * declare when a structure stops matching, so the build fails instead.
 *
 * Each declaration here must match its Rust declaration. The structures use the
 * C field names so that each field can be checked by name. A new C field that
 * fits in existing padding moves nothing, so these checks cannot see one.
 */

#include <stddef.h>

#include "ipi.h"
#include "ipi_weighted_results.h"

#define CHECK_SIZE(rust, c) \
	typedef char check_##rust##_size[sizeof(rust) == sizeof(c) ? 1 : -1]

#define CHECK_FIELD(rust, c, field) \
	typedef char check_##rust##_##field[ \
		(offsetof(rust, field) == offsetof(c, field) && \
		sizeof(((rust *)0)->field) == sizeof(((c *)0)->field)) ? 1 : -1]

bool fiftyoneDegreesIpiGetPublished(
	fiftyoneDegreesResourceManager *manager,
	fiftyoneDegreesDate *date);

bool fiftyoneDegreesIpiGetNextUpdate(
	fiftyoneDegreesResourceManager *manager,
	fiftyoneDegreesDate *date);

fiftyoneDegreesStatusCode fiftyoneDegreesIpiGetPublishedFromFile(
	const char *fileName,
	fiftyoneDegreesDate *date);

size_t fiftyoneDegreesIpiGetEvidenceKeys(
	fiftyoneDegreesDataSetIpi *dataSet,
	char *buffer,
	size_t length,
	const char *separator);

fiftyoneDegreesStatusCode fiftyoneDegreesIpiGetProductFromFile(
	const char *fileName,
	char *buffer,
	size_t length,
	size_t *needed);

uint32_t fiftyoneDegreesIpiGetPropertyCount(
	fiftyoneDegreesDataSetIpi *dataSet);

bool fiftyoneDegreesIpiGetProperty(
	fiftyoneDegreesDataSetIpi *dataSet,
	uint32_t propertyIndex,
	uint8_t *valueType,
	uint8_t *componentId,
	uint8_t *displayOrder,
	bool *isMandatory,
	bool *isList,
	bool *isObsolete,
	bool *show,
	bool *showValues,
	uint32_t *mapCount,
	bool *isAvailable,
	int *requiredPropertyIndex,
	fiftyoneDegreesException *exception);

bool fiftyoneDegreesIpiGetPropertyValueIndexes(
	fiftyoneDegreesDataSetIpi *dataSet,
	uint32_t propertyIndex,
	uint32_t *firstValueIndex,
	uint32_t *valueCount,
	long *defaultValueIndex,
	fiftyoneDegreesException *exception);

char* fiftyoneDegreesIpiGetPropertyText(
	fiftyoneDegreesDataSetIpi *dataSet,
	uint32_t propertyIndex,
	fiftyoneDegreesPropertyText text,
	char *buffer,
	size_t bufferLength,
	fiftyoneDegreesException *exception);

char* fiftyoneDegreesIpiGetPropertyMapText(
	fiftyoneDegreesDataSetIpi *dataSet,
	uint32_t propertyIndex,
	uint32_t mapIndex,
	char *buffer,
	size_t bufferLength,
	fiftyoneDegreesException *exception);

bool fiftyoneDegreesIpiGetValue(
	fiftyoneDegreesDataSetIpi *dataSet,
	uint32_t valueIndex,
	uint32_t *propertyIndex,
	void *state,
	void (*method)(
		void *state,
		fiftyoneDegreesValueText text,
		const char *value),
	fiftyoneDegreesException *exception);

long fiftyoneDegreesIpiGetValueIndex(
	fiftyoneDegreesDataSetIpi *dataSet,
	uint32_t propertyIndex,
	const char *valueName,
	fiftyoneDegreesException *exception);

char* fiftyoneDegreesIpiGetValueText(
	fiftyoneDegreesDataSetIpi *dataSet,
	uint32_t valueIndex,
	fiftyoneDegreesValueText text,
	char *buffer,
	size_t bufferLength,
	fiftyoneDegreesException *exception);

uint32_t fiftyoneDegreesIpiGetComponentCount(
	fiftyoneDegreesDataSetIpi *dataSet);

bool fiftyoneDegreesIpiGetComponent(
	fiftyoneDegreesDataSetIpi *dataSet,
	uint32_t componentIndex,
	uint8_t *componentId,
	uint32_t *defaultProfileOffset);

char* fiftyoneDegreesIpiGetComponentName(
	fiftyoneDegreesDataSetIpi *dataSet,
	uint32_t componentIndex,
	char *buffer,
	size_t bufferLength,
	fiftyoneDegreesException *exception);

bool fiftyoneDegreesIpiGetProfileByOffset(
	fiftyoneDegreesDataSetIpi *dataSet,
	uint32_t profileOffset,
	uint8_t *componentId,
	fiftyoneDegreesException *exception);

/* Rust passes these enumerations as an int, and has the values as constants. */
#define CHECK_TEXT(c, value) typedef char check_##c[c == value ? 1 : -1]

typedef int RustPropertyText;
CHECK_SIZE(RustPropertyText, fiftyoneDegreesPropertyText);
typedef int RustValueText;
CHECK_SIZE(RustValueText, fiftyoneDegreesValueText);
CHECK_TEXT(FIFTYONE_DEGREES_PROPERTY_TEXT_NAME, 0);
CHECK_TEXT(FIFTYONE_DEGREES_PROPERTY_TEXT_DESCRIPTION, 1);
CHECK_TEXT(FIFTYONE_DEGREES_PROPERTY_TEXT_CATEGORY, 2);
CHECK_TEXT(FIFTYONE_DEGREES_PROPERTY_TEXT_URL, 3);
CHECK_TEXT(FIFTYONE_DEGREES_PROPERTY_TEXT_DEFAULT_VALUE, 4);
CHECK_TEXT(FIFTYONE_DEGREES_VALUE_TEXT_NAME, 0);
CHECK_TEXT(FIFTYONE_DEGREES_VALUE_TEXT_DESCRIPTION, 1);
CHECK_TEXT(FIFTYONE_DEGREES_VALUE_TEXT_URL, 2);

#pragma pack(push, 1)
typedef struct {
	int16_t year;
	uint8_t month;
	uint8_t day;
} RustDate;
#pragma pack(pop)
CHECK_SIZE(RustDate, fiftyoneDegreesDate);
CHECK_FIELD(RustDate, fiftyoneDegreesDate, year);
CHECK_FIELD(RustDate, fiftyoneDegreesDate, month);
CHECK_FIELD(RustDate, fiftyoneDegreesDate, day);

typedef struct {
	const char *file;
	const char *func;
	int line;
	int status;
} RustException;
CHECK_SIZE(RustException, fiftyoneDegreesException);
CHECK_FIELD(RustException, fiftyoneDegreesException, file);
CHECK_FIELD(RustException, fiftyoneDegreesException, func);
CHECK_FIELD(RustException, fiftyoneDegreesException, line);
CHECK_FIELD(RustException, fiftyoneDegreesException, status);

typedef struct {
	void *active;
} RustResourceManager;
CHECK_SIZE(RustResourceManager, fiftyoneDegreesResourceManager);
CHECK_FIELD(RustResourceManager, fiftyoneDegreesResourceManager, active);

typedef struct {
	const char **array;
	int count;
	const char *string;
	void *existing;
} RustPropertiesRequired;
CHECK_SIZE(RustPropertiesRequired, fiftyoneDegreesPropertiesRequired);
CHECK_FIELD(RustPropertiesRequired, fiftyoneDegreesPropertiesRequired, array);
CHECK_FIELD(RustPropertiesRequired, fiftyoneDegreesPropertiesRequired, count);
CHECK_FIELD(RustPropertiesRequired, fiftyoneDegreesPropertiesRequired, string);
CHECK_FIELD(RustPropertiesRequired, fiftyoneDegreesPropertiesRequired, existing);

typedef struct {
	uint8_t *ptr;
	uint32_t allocated;
	uint32_t used;
} RustData;
CHECK_SIZE(RustData, fiftyoneDegreesData);
CHECK_FIELD(RustData, fiftyoneDegreesData, ptr);
CHECK_FIELD(RustData, fiftyoneDegreesData, allocated);
CHECK_FIELD(RustData, fiftyoneDegreesData, used);

typedef struct {
	RustData data;
	void *handle;
	const void *collection;
} RustCollectionItem;
CHECK_SIZE(RustCollectionItem, fiftyoneDegreesCollectionItem);
CHECK_FIELD(RustCollectionItem, fiftyoneDegreesCollectionItem, data);
CHECK_FIELD(RustCollectionItem, fiftyoneDegreesCollectionItem, handle);
CHECK_FIELD(RustCollectionItem, fiftyoneDegreesCollectionItem, collection);

typedef struct {
	int32_t valueType;
	int requiredPropertyIndex;
	uint32_t rawWeighting;
} RustWeightedValueHeader;
CHECK_SIZE(RustWeightedValueHeader, fiftyoneDegreesWeightedValueHeader);
CHECK_FIELD(RustWeightedValueHeader, fiftyoneDegreesWeightedValueHeader, valueType);
CHECK_FIELD(RustWeightedValueHeader, fiftyoneDegreesWeightedValueHeader, requiredPropertyIndex);
CHECK_FIELD(RustWeightedValueHeader, fiftyoneDegreesWeightedValueHeader, rawWeighting);

typedef struct {
	RustWeightedValueHeader header;
	int32_t value;
} RustWeightedInt;
CHECK_SIZE(RustWeightedInt, fiftyoneDegreesWeightedInt);
CHECK_FIELD(RustWeightedInt, fiftyoneDegreesWeightedInt, header);
CHECK_FIELD(RustWeightedInt, fiftyoneDegreesWeightedInt, value);

typedef struct {
	RustWeightedValueHeader header;
	double value;
} RustWeightedDouble;
CHECK_SIZE(RustWeightedDouble, fiftyoneDegreesWeightedDouble);
CHECK_FIELD(RustWeightedDouble, fiftyoneDegreesWeightedDouble, header);
CHECK_FIELD(RustWeightedDouble, fiftyoneDegreesWeightedDouble, value);

typedef struct {
	RustWeightedValueHeader header;
	bool value;
} RustWeightedBool;
CHECK_SIZE(RustWeightedBool, fiftyoneDegreesWeightedBool);
CHECK_FIELD(RustWeightedBool, fiftyoneDegreesWeightedBool, header);
CHECK_FIELD(RustWeightedBool, fiftyoneDegreesWeightedBool, value);

typedef struct {
	RustWeightedValueHeader header;
	uint8_t value;
} RustWeightedByte;
CHECK_SIZE(RustWeightedByte, fiftyoneDegreesWeightedByte);
CHECK_FIELD(RustWeightedByte, fiftyoneDegreesWeightedByte, header);
CHECK_FIELD(RustWeightedByte, fiftyoneDegreesWeightedByte, value);

typedef struct {
	RustWeightedValueHeader header;
	RustData stringData;
	const char *value;
} RustWeightedString;
CHECK_SIZE(RustWeightedString, fiftyoneDegreesWeightedString);
CHECK_FIELD(RustWeightedString, fiftyoneDegreesWeightedString, header);
CHECK_FIELD(RustWeightedString, fiftyoneDegreesWeightedString, stringData);
CHECK_FIELD(RustWeightedString, fiftyoneDegreesWeightedString, value);

typedef struct {
	RustData valuesData;
	RustData itemsData;
	RustWeightedValueHeader **items;
	uint32_t itemsCount;
} RustWeightedValuesCollection;
CHECK_SIZE(RustWeightedValuesCollection, fiftyoneDegreesWeightedValuesCollection);
CHECK_FIELD(RustWeightedValuesCollection, fiftyoneDegreesWeightedValuesCollection, valuesData);
CHECK_FIELD(RustWeightedValuesCollection, fiftyoneDegreesWeightedValuesCollection, itemsData);
CHECK_FIELD(RustWeightedValuesCollection, fiftyoneDegreesWeightedValuesCollection, items);
CHECK_FIELD(RustWeightedValuesCollection, fiftyoneDegreesWeightedValuesCollection, itemsCount);

typedef struct {
	RustCollectionItem item;
	uint32_t rawWeighting;
} RustProfilePercentage;
CHECK_SIZE(RustProfilePercentage, fiftyoneDegreesProfilePercentage);
CHECK_FIELD(RustProfilePercentage, fiftyoneDegreesProfilePercentage, item);
CHECK_FIELD(RustProfilePercentage, fiftyoneDegreesProfilePercentage, rawWeighting);
